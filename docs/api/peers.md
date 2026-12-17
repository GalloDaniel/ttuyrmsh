# What two peers know that we can use

Two projects speak the same internal Teams APIs and have written down more
than we have. This page maps what we can take from them, ranked by our
premise: few users, served as efficiently as possible, from a terminal,
with no browser running.

| Project | What it is | Pinned at | License: what we may take |
|---|---|---|---|
| [danieldaeschle/rusty-teams](https://github.com/danieldaeschle/rusty-teams) | Rust + GPUI desktop client (about 413k lines). Signs in through a hidden browser page (ADR 0003 rejects a stored refresh token). Graph first, chat service for the gaps | `70533cc` (2026-12-16) | **MIT**: code and data files may be copied, with the copyright line |
| [YourSandwich/mautrix-teams](https://github.com/YourSandwich/mautrix-teams) | Matrix bridge in Go. Its `docs/openapi/teams-webclient.yaml` (91 paths) cites the source or HAR capture of every claim | `e1d3018` (2026-11-17) | **AGPL-3.0**: facts only (endpoints, bodies, shapes). No code, no tables copied verbatim |

Our own map is [`openapi.yaml`](openapi.yaml). Paths below are relative
to the clones (`git clone --depth 1`).

## 1. Fewer requests, less work at rest

### Presence by push, not by polling

**What we do now:** the TUI asks `getpresence` every 60 s for the chats it
shows (`tui.rs`, `teams::presence`).

**What the peers do:** subscribe once over the Trouter socket we already
keep open:

```
POST https://presence.teams.microsoft.com/v1/pubsub/subscriptions/{endpointId}
headers: Authorization (presence token), x-ms-endpoint-id: {endpointId},
         x-ms-client-user-agent: Teams-V2-Desktop
{ "trouterUri": "<surl>TeamsUnifiedPresenceService",
  "subscriptionsToAdd": [{ "mri": "8:orgid:…" }, …],
  "subscriptionsToRemove": [], "shouldPurgePreviousSubscriptions": false }
```

- The pushes arrive on the socket as `{ presence: [{ mri, etag, presence: { availability, activity, note.message, calendarData.isOutOfOffice } }] }`.
- Drop a push whose `etag` was already seen.
- Renew the subscriptions after every reconnect.

Sources: mautrix `pkg/msteams/presence.go` (facts only); rusty
`crates/chatsvc/src/presence.rs` and `realtime/event.rs`.

### Trust the socket, poll rarely

**What we do now:** we still poll every 30 s while push works
(`POLL_PUSHED`).

**What rusty measured** (ADR 0040, `docs/decisions/0040-…`), with push working:

- the chat list alone every 3 min, and chat list plus folders every 10 min;
- one read at once after a reconnect or a lost push;
- a new message, a thread change or an unknown chat reads only the chat list, after a 2 s settle;
- a read done on another device is the only thing no push carries: it clears its unread mark at the next 3 min read.

This took them from about 290 requests an hour to about 115.

**How they know the socket works:** they send the activity state with an
ack id and wait up to 4 s for the server's ack. No ack means the socket is
dead: reconnect without backoff. Constants: ping every 30 s, 100 s of
silence means dead, re-register every 40 min. See
`crates/chatsvc/src/realtime/native.rs` and `realtime/liveness.rs`.

### Jump to a message in one request

**What we do now:** a click on a quote, or on a search hit outside the
loaded pages, pages backwards until the message shows.

**What rusty does:** fetch the window around the message directly:

```
GET {chatsvc}/v1/users/ME/conversations/{conv}/messages/epochTimeStamp/{messageId}
    ?pageSize=20&direction=BIDIRECTIONAL&includeMetadata=true&locationType=Primary
```

- `direction` can also be `BACKWARD` or `FORWARD`.
- `_metadata.backwardLink` and `forwardLink` end in `epochTimeStamp/{n}`: those are the next cursors either way.

Source: rusty `crates/chatsvc/src/window.rs` (MIT).

## 2. No browser at all: device-code login

**Today `ttuyrmsh login` needs Chrome.** The mautrix map records that our
client id (`1fec8e78-bce4-4aaf-ab1b-5451cc387264`) gets a device code at
tenant `common`. It is refused at `consumers` (`AADSTS70002`).

The flow:

```
POST https://login.microsoftonline.com/organizations/oauth2/v2.0/devicecode
     client_id=1fec8e78-…&scope=https://api.spaces.skype.com/.default openid profile offline_access
  → { device_code, user_code, verification_uri, expires_in, interval }

POST https://login.microsoftonline.com/organizations/oauth2/v2.0/token   (every `interval` s)
     client_id=…&grant_type=urn:ietf:params:oauth:grant-type:device_code&device_code=…
  → authorization_pending: wait; slow_down: interval += 5 s; else the tokens
```

The user signs in on any device (a phone will do). Then everything follows
from the refresh token, as now. A login over SSH, with nothing graphical on
the machine, fits the terminal niche.

**To check:** a tenant can block the device-code flow with conditional
access. Keep the browser login as the fallback. Source: mautrix
`pkg/msteams/auth.go` (`StartDeviceCode`, `PollDeviceCode`; facts only).

## 3. Answers to our open questions (ROADMAP)

### The ring of a 1:1 call

**Answered.** It takes a second registration at the registrar, beside our
`TeamsCDLWebWorker` one:

```
{ "clientDescription": { "appId": "SkypeSpacesWeb", "aesKey": "", "languageId": "en-US",
    "platform": "chrome", "templateKey": "SkypeSpacesWeb_2.6", "platformUIVersion": "1415/…",
    "productContext": "" },
  "registrationId": "{endpointId}", "nodeId": "",
  "transports": { "TROUTER": [{ "context": "", "path": "{surl}", "ttl": 3600 }] } }
```

**Beside, not instead (tried):** with the chat registration's `registrationId`
and `path`, the calls registration replaces it and chat events stop (rusty
runs it on a separate instance). We give it its own id and the path
`{surl}SkypeSpacesWeb`; then both arrive on the one socket. It lives an
hour, so it is made again every 40 minutes.

**What arrives:** a call comes as a Trouter request whose body is
`{ evt, gp | cp }`:

- `evt` 107 is a Teams call, 109 a group video call;
- `gp` is base64 JSON;
- `cp` is base64 deflate, zlib or gzip.

Inside, `callNotification.from.id` and `callNotification.from.displayName` name
the caller; there are also the call's `links`, `callId` and `participantId`.

**What to build:** to notice a call (and open Teams web to answer it), we
only need the decode. We don't need the call legs. Sources: rusty
`crates/chatsvc/src/realtime/native.rs` (`registration_body`) and
`crates/calling/src/push.rs` (MIT).

### A message blocked by policy (DLP)

Neither project knows its shape. It stays open.

### Notes messages with `deletetime` that still show

Neither project covers it. Rusty treats `Text`, `Event/Call` and
`RichText*` as user messages in its windows. It stays ours to settle.

## 4. Cheap features, data already mapped

| What | How | Source |
|---|---|---|
| **All Teams emoticon keys** (we know 103) | `crates/app/assets/emoticons.tsv`: 1,653 rows of `key, emoji, version, size, …, name`. `crates/chatsvc/assets/emotions.tsv`: emoji to every reaction key. Copying them is allowed with the MIT line | rusty (MIT) |
| Organization custom emoji | `GET https://teams.microsoft.com/api/csa/{region}/api/v1/customemoji/metadata` (CSA token). 403 means none. Keys are `name;id` | rusty `chatsvc/src/custom_emojis.rs` |
| **Missed calls** | `GET …/conversations/48:calllogs/messages?view=msnp24Equivalent&pageSize=200`. Each log has `callDirection` and `callState` (`missed`…), connect time and duration | rusty `chatsvc/src/calllog.rs` |
| Link previews without fetching third-party sites | `GET https://{region}-prod.asyncgw.teams.microsoft.com/urlp/v1/url/info?url={encoded}` (skype token) returns OpenGraph data. `…/image/Thumbnail?url=` returns the preview picture. A message's own `properties.links` may already carry it | rusty `chatsvc/src/links.rs` |
| **Meeting transcripts** (for MCP summaries) | (1) `GET https://teams.microsoft.com/api/mcps/{geo}/contents/?threadId={meeting thread}&recapCallId={callId}`, token scope `6bc3b958-689b-49f5-9006-36d165f30e00/.default`. The `callId` comes from a `RichText/Media_CallTranscript` message, or from the `<callId>` of an `Event/Call` `callEnded`. (2) The resource of `type: TranscriptV2`: its `location` before `/versions/`, plus `/media/transcripts/{metadata.transcriptId}/streamContent?is=1&applymediaedits=false`, with a SharePoint token for that host, gives WebVTT. The `<v Speaker>` tags carry the speaker | mautrix `pkg/msteams/transcripts.go` (facts only) |
| Others see us active or idle | `PUT presence…/v1/me/endpoints/` with `{ id, availability: "Available", activity: "Available", activityReporting, deviceType: "Web" }`, then `POST …/v1/me/reportmyactivity/` with `{ endpointId, isActive }` when the user goes idle or comes back. Headers: `x-ms-endpoint-id` and `x-ms-client-user-agent` | rusty `chatsvc/src/presence.rs` |
| Out of office | `presence.calendarData.isOutOfOffice` (push or `getpresence`). The text is in `GET {mt}/beta/users/automaticRepliesSetting`, or Graph `mailboxSettings` | both |
| Urgent messages allowed? | `POST {mt}/beta/users/useraggregatesettings` with `{ "messagingPolicy": true }`. Read `messagingPolicy.value.allowPriorityMessages` (missing means allowed) and `allowPasteInternetImage` | rusty `chatsvc/src/messaging_policy.rs` |
| Message translation | CSA `POST /chats/{id}/messages/languages/{language}`; `GET /translator/languages?locale=` | rusty `chatsvc/src/translate.rs` |
| Pinned messages of a chat | CSA `GET, PUT /chats/{id}/pinbar` | rusty `chatsvc/src/pins/pinbar.rs` |
| Group chat pictures | `GET {mt}/beta/users/{self oid}/mergedProfilePicturev2` (composite). A set picture is thread property `picture` (`URL@` + an AMS `avatar/group` object) | mautrix map; rusty |
| Download a shared file with a short-lived URL | `GET https://{host}/_api/v2.0/shares/{shareId}/driveItem/` | mautrix map |

## 5. What they have that we leave out

These stay out by our own decision ("Out for now"):

- calls and meetings media: rusty `crates/calling` (54k lines), mautrix `pkg/teamsmedia`;
- channels and teams;
- Google Calendar and CalDAV;
- Copilot (AugLoop);
- team administration;
- personal accounts (Teams Free).

The maps are there when that changes. For personal accounts:

- mautrix gives the client ids and the device code: `8ec6bc83-…` at `consumers`, with scope `https://mtsvc.fl.teams.microsoft.com/teams.mt.readwrite`;
- after login, the consumer authz returns the skype token;
- rusty's "Personal Teams Free" section has the headers (`ms-ic3-product: tfl`).

## 6. How they work, worth copying

- **Decision records** (rusty `docs/decisions/`): one page per choice, with its context and its cost in numbers. ADR 0040 is the model.
- **Every internal endpoint in one table** (rusty `docs/research/internal-endpoints.md`), with a "could Graph do it?" column. A test fails when an internal host appears outside its module.
- **Evidence on each claim** (mautrix `x-evidence`: a function name, another project's file at a pinned commit, or `captured: …`). Our `x-ttuyrmsh` is half of that.
- **Shared HTTP behaviour, written once** (mautrix, "Shared behaviour"):
  - refresh a token within 60 s of expiry;
  - on a 401, refresh once and retry once;
  - 403, 404 and 429 are not retried;
  - an empty 200 is an error.

## 7. Suggested order

1. Presence by push, and the socket proof with rusty's poll intervals. This is the biggest cut in requests and wakeups, in the TUI's main loop.
2. Device-code login (`ttuyrmsh login --device`), the browser login kept as the fallback.
3. The window around a message (quotes, search hits).
4. The emoticon table (MIT).
5. Noticing an incoming 1:1 call: a second registration and the `evt` 107/109 decode.
6. Meeting transcripts in the MCP: summaries of a meeting, not only of its chat.
7. Missed calls, then the smaller rows of section 4.
