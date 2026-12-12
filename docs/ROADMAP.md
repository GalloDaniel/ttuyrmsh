# Roadmap

ttuyrmsh exists to use as little RAM as possible, leaving room for the
things that actually need it (AI agents, builds). Every item below is
weighed against that. When in doubt, data lives on disk and only what is on
screen lives in memory.

## Principles

- **RAM budget.** Measure resident memory (RSS) before and after each
  feature. A change that costs RAM has to say why it is worth it.
- **Disk is the source of truth, RAM is a window.** Conversations, messages
  and names are cached on disk; memory holds the open conversation's
  visible part plus a margin.
- **Fewer requests.** On start, sync only what arrived after the saved
  cursor. Scrolling reads from disk first and goes to the network only when
  the disk runs out.
- **No browser where a file will do.** Chromium weighs more than all of
  ttuyrmsh. Use it for login and meetings; download attachments and open
  them in the system's app instead.
- **Images follow the same window rule.** Any image processing (previews,
  thumbnails) applies only to what is on screen plus a margin: decode,
  draw, drop the pixel buffer. Prefer small versions over decoding
  originals. Opening an image or file still means streaming it to disk and
  handing it to the system's viewer.

## Decisions

- **Cache retention:** no time limit, and `logout` does not delete the
  cache. The cache is a file with work conversations in it: create it with
  mode 0600, like `session.json`. Revisit once the project is under more
  stress.
- **Raw JSON on disk, compact struct in RAM.** Messages keep their original
  JSON on disk (compressed), so using a new field later means re-parsing
  what is stored, not downloading history again. Memory holds only typed
  fields that are actually used.
- **The cache stores links, not files.** Images and attachments stay on
  Teams' servers; the cache keeps the message with its link to the
  original. Downloads go to the private temporary folder, as images do
  today. The one possible exception is small previews (see Experiments),
  if measuring shows they are worth keeping.
- **Stay on the internal chat service** (chatsvc), not Microsoft Graph, and
  stay focused on chats.

## Known issue to check first

`Message::is_chat()` (`crates/ttuyrmsh-core/src/chatsvc.rs`) accepts only
the `Text`, `RichText` and `RichText/Html` types, and `is_deleted()` treats
an empty `content` as deleted. Messages that are only a file or only a bot
card may therefore be hidden entirely. Not confirmed yet.

## Message JSON: what we read and what we ignore

Read today: `id`, `messagetype`, `content`, `from`, `imdisplayname`,
`composetime`, `originalarrivaltime`, `clientmessageid`, and from
`properties` only `edittime`, `deletetime`, `emotions`,
`originalMessageContext`.

Probably present and ignored (from the Teams web client and purple-teams;
to be confirmed with `inventory`):

| Field / type | What it is | Worth it? |
|---|---|---|
| `properties.files` | Attachments: name, type, SharePoint/OneDrive link | Yes, essential; may also explain hidden messages |
| `properties.mentions` | Who was mentioned, including you | Yes: "you were mentioned", notification priority, groundwork for sending mentions |
| `properties.importance` | Important / urgent | Yes, cheap: ❗ on the bubble, notify even when muted |
| `properties.cards`, `RichText/Media_Card` | Adaptive cards from bots and webhooks | Yes for developers; text plus buttons as links covers most |
| `Event/Call` | Call started, ended, missed | Yes: "missed call" in a 1:1 matters |
| `ThreadActivity/*` | Joined, left, renamed, meeting recording | Yes, as a quiet line between bubbles |
| `version` | Changes when the message is edited | Yes, for cache coherence without refetching content |
| Policy / DLP block | Message blocked by company policy | Yes: say so instead of vanishing |
| `properties.links` | Link previews | Maybe the title only |
| `subject` | Message subject | Show if present |
| Token names, `skypeguid`, `contenttype`, `s2spartnername` | Internal metadata | No |

## Plan

0. **Measure and inventory**
   - `--stats` (or a debug footer) reading RSS from `/proc/self/status`;
     record a baseline and set the RAM budget.
   - `ttuyrmsh inventory`: walk the last N messages of recent chats and
     count each `messagetype` and each `properties` key with its value type,
     plus one example per shape with values replaced by their type. No
     message text, names or links, so the output is safe to share.
   - Review the `is_chat()` / `is_deleted()` filter with what it shows.
   - Check whether the Teams media service offers reduced versions of
     images (thumbnails), for the preview experiment.
1. **Sync foundations**
   - Tests for `sync.rs` (cursor and window logic is pure).
   - Widen `sync::Event` beyond `NewMessage`: `Edited`, `Deleted`,
     `ReactionsChanged`, `ReadElsewhere`, later `Typing`.
   - Compact message struct, designed from the inventory.
2. **Disk cache (SQLite)**
   - `~/.local/share/ttuyrmsh/cache.db`, mode 0600, small page cache, no
     mmap.
   - Conversations, messages (raw compressed + compact columns), names,
     sync cursor.
   - In memory, only the open conversation's window.
   - `version` for coherence; always fetch the newest page when a
     conversation opens and trust the disk for older ones. Check whether
     chatsvc returns edits of old messages.
   - **Background backfill** until every chat's history is complete
     (needed for local search, step 8). Starts right after the cache so
     history is complete by the time search lands.
     - Same code as scrolling past the oldest message (`older_page`);
       pages go straight to disk, never accumulate in memory.
     - Order: most recently active chats first, newest pages first, so
       search is useful early.
     - Resumable: per chat, the backward link and a "complete" flag in the
       cache; a restart picks up where it stopped. The chat list itself
       may need paging to reach old chats.
     - Gentle: one request at a time, a pause between pages, yield to
       anything the user is doing, back off on 429/5xx. The official
       client never bulk-downloads history, so the pace should look
       unremarkable.
     - Visible: progress in the UI (e.g. "history 63%"), and search says
       when it is searching an incomplete history.
     - Optional `ttuyrmsh backfill` to run it from the CLI (overnight,
       first install).
     - Measure disk size per thousand messages; edits and deletions of old
       messages still need the coherence check above.
3. **Received attachments and cheap wins**
   - Show files as a chip on the bubble (`📎 report.xlsx · 2.3 MB`).
   - Download streamed to disk with a SharePoint token
     (`Session::token_for`), same rules as `media.rs`: the token only goes
     to Microsoft hosts. Opening in the browser is the fallback.
   - Whatever the inventory confirms: importance, missed calls, activity
     lines, policy blocks, received mentions.
   - Call history: the `48:calllogs` system conversation (hidden today as
     `ConversationKind::System`) plus `Event/Call` messages.
4. **Edit and delete own messages**, shown both ways through the new
   events.
5. **Sending attachments**
   - Images first (Teams media service, the `amsreferences` field).
   - Then files: upload to the user's OneDrive ("Microsoft Teams Chat
     Files"), grant access to the chat members, send the reference. Large
     files in chunks. CLI: `ttuyrmsh send 3 --file build.log`.
6. **Trouter push** instead of polling every 5 s (`tui.rs` `POLL`): less
   traffic, real time, and it unlocks "typing…". `sync.rs` already expects
   Trouter to only decide when to tick.
   - Incoming call notification ("Ana is calling"), with a key that opens
     the call in the browser to answer. Starting a call opens a Teams call
     link the same way. The browser costs RAM only during the call.
7. **Sending mentions** (with autocomplete in the message box) and
   **starting a new 1:1 chat** (people search).
8. **Search**: local first with SQLite FTS5 over the cache filled by the
   backfill (instant, no network, no new token), server search for what
   was never downloaded. **Adaptive cards** rendering.

9. **Calendar**, built from what Teams itself offers. Same RAM rule as
   history: events in SQLite, only the visible ones in memory.
   - **Map first.** Export a HAR from the Teams web calendar while
     browsing, answering an invite and starting a new meeting. A local
     script reduces it to endpoints, methods and data shapes with values
     replaced by their type; the raw HAR holds tokens and content and never
     leaves the machine. Cover: events in a range, details (attendees and
     responses, location, body, recurrence, join link), all-day and
     out-of-office, time zone and working hours, responses (accept,
     tentative, decline, with a message, propose a new time), creating and
     editing meetings with a Teams link and attendee availability, the
     event's meeting chat and its reminder time. Candidate sources: Graph
     `calendarView`, Outlook REST, the Teams middle tier
     (`Session::middle_tier_url`). A built-in DevTools traffic recorder
     (needs a websocket client) only if more areas need mapping later.
   - **Read.**
     - Agenda pane on the right, shown when the terminal is wide enough
       (around 130 columns); `F3` toggles it. Narrow terminals get a
       one-line strip above the conversation instead:
       `▶ 14:00 Daily (in 5 min) · then 15:30 Review`.
     - A continuous list, not an hour grid: day separators, free gaps
       condensed into one line, overlapping meetings as lines with the
       same time, your response as a mark (✓ ? ✗). Infinite scroll both
       ways across days, with the "now" line and the current/next meeting
       centered.
     - `ttuyrmsh agenda` (and `--json`, so AI agents can ask what is next
       and get the join link).
     - Reminder notifications before each meeting.
   - **Act.** `Tab` cycles focus through list, conversation and agenda;
     clicks work as elsewhere. On an event: `Enter` opens its meeting chat
     in the middle pane, `j` joins, `a`/`t`/`d` accept, tentative,
     decline, `n` creates a meeting.
## Experiments

- **Inline image previews**, measured before deciding. Try
  `ratatui-image` with each protocol it picks (sixel, kitty graphics,
  iTerm2 inline images, Unicode half-blocks) and record peak and steady
  RSS, binary size and behaviour inside tmux. Combine what helps:
  - previews only for messages on screen plus a margin, never the whole
    history;
  - a reduced version from Teams when available, instead of decoding the
    original (a phone photo decodes to about 48 MB);
  - the pixel buffer dropped right after drawing; small rendered previews
    possibly kept on disk so they are not fetched or decoded again;
  - with the kitty protocol, passing a file path so the terminal decodes
    it (still RAM on the machine, but outside ttuyrmsh).
  Off by default until the numbers say otherwise; the 📷 box and the
  external viewer stay.

## Housekeeping

- Split `tui.rs` (one large `impl App`) into chat list, conversation and
  message box before it grows further.
- Release profile in `Cargo.toml` (`lto`, `panic = "abort"`, `strip`).
- README "Scope" still lists reactions as out; they are implemented.
- `Cargo.toml` `repository` is still the `<you>` placeholder.

## Out for now

- Channels and teams (if ever, read-only first).
- Calls inside the app (audio/video media, Teams call signaling): the
  biggest possible project and the heaviest in RAM. Calls are noticed
  (step 6) and answered in the browser instead.
- Multiple accounts at once.
