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
- **Edits and deletions are kept as versions.** Every version the sync
  sees is stored, including the content of deleted messages. The
  conversation shows "message deleted" in place, and the history of edits
  and the deleted content can be opened from there.
- **Stay on the internal chat service** (chatsvc), not Microsoft Graph, and
  stay focused on chats.
- **A GUI next to the TUI, over the same core** (the user, 2026-12-15).
  `crates/ttuyrmsh-gui`: a Teams-like window in the system webview
  (Tauri; WebKitGTK on Linux), plain HTML/CSS/JS, Phosphor icons. It costs
  ~5x the TUI's memory (213 MB against 43; WebKitGTK's floor is ~200) and
  still ~5x less than Teams (bench/README.md), and it opens the project to
  people who will not live in a terminal: a Teams lite. The core carries
  the hard part, so features land there first and each front-end draws
  them. Same rules in the GUI: the page holds a window of messages, the
  rest stays on disk; message HTML is sanitized in Rust.

## Open questions

- **Image previews in a terminal that draws images (the user).**
  `--previews` asks the terminal how it draws images; only the half
  blocks were seen (the test pty and the user's Guake draw none). To try
  when there is one: kitty, WezTerm or Ghostty (kitty protocol), foot or
  Konsole (sixel); inside tmux, with `set -g allow-passthrough on`.
- **Answering an invitation and joining a meeting (the user).** The
  agenda's `a`/`t`/`d` (and `A`/`T`/`D` with a message) call Graph's
  documented `accept`/`tentativelyAccept`/`decline` with `sendResponse`,
  and `j` opens the join link; both are seen by others, so neither was
  tried here. The keys were hard to find (the user, 2026-12-15): the
  selected event now has buttons under it (a✓ t? d✗, j join, m⋯) and a
  menu (right-click or `m`: join, its chat, the answers, with a message,
  Outlook, cancel yours). Try them on a real invitation.
- **The ring of a 1:1 call (the user, with someone who calls).** Mapped by
  rusty-teams (see [`api/peers.md`](api/peers.md#the-ring-of-a-11-call)):
  a second registration (`SkypeSpacesWeb_2.6`, `productContext`) and a
  pushed `{evt: 107|109, gp|cp}` naming the caller. Built: TUI, GUI and
  `watch` say who is calling (Alt+J / a click opens the chat in Teams web
  to answer); chat events still arrive beside it (tried). The ring
  itself needs a real call: when someone calls you, see if ttuyrmsh
  says so.
- **The test call, by ear (the user).** `ttuyrmsh call --test` (built
  with `--features calls`, clang needed, see `vendor/README.md`) calls
  Teams' test bot: tried with a tone (2026-12-17), the bot's greeting
  and our tone came back. Try it with your microphone and headphones
  (without `--tone`) and say how it sounds.
- **Away when idle (the user, with no other Teams open).** The TUI and
  GUI register as a presence device and report active/inactive over the
  push socket (5 minutes without input). With Teams open elsewhere the
  status is that device's; close the others, leave ttuyrmsh alone 5
  minutes and see whether you show as Away, then Available on a key.
- **A message blocked by policy (the user, when one shows up).** None of
  the 304,764 cached messages has a policy/DLP property, so its shape is
  unknown. If one comes, `ttuyrmsh inventory` lists its fields (no
  content) and the bubble can say "blocked by policy" instead of showing
  it as a normal message.

What rusty-teams and mautrix-teams already know that we can use (presence
by push, rarer polling, device-code login, the window around a message,
transcripts, the emoticon table…), ranked, is in
[`api/peers.md`](api/peers.md).

## Known issue to check first

`Message::is_chat()` (`crates/ttuyrmsh-core/src/chatsvc.rs`) accepts only
the `Text`, `RichText` and `RichText/Html` types, and `is_deleted()` treats
an empty `content` as deleted. Messages that are only a file or only a bot
card may therefore be hidden entirely. **Confirmed** by `ttuyrmsh
inventory` (30 chats, 5327 messages, 2026-12-13): 10 messages had empty
content and no `deletetime`, all 10 with files, and were hidden. Also
hidden by the type filter: `RichText/Media_Card` (bot cards),
`Event/Call`, call recordings and transcripts, and `ThreadActivity/*`.
**Fixed:** file-only messages and bot cards are bubbles now, and the
events are quiet lines between them (`crates/ttuyrmsh-core/src/activity.rs`).

To check (2026-12-14): a few Notes messages (test ones of 13 and 14/12)
still show in the TUI and in Teams web, but the service lists them with
`deletetime` (`ttuyrmsh read 48:notes` skips them, the cache holds them
as deleted, search can't find them). Find where the TUI's bubbles come
from for those and which side is right.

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
     record a baseline and set the RAM budget. **Baseline (2026-12-13):
     15.5 MB RSS** in normal TUI use, 18 MB at the highest seen (WSL,
     release build). **RAM budget: 20 MB**; a feature that pushes past it
     has to make its case.
     Done: `--stats` shows RSS and its peak in the status line.
   - `ttuyrmsh inventory`: walk the last N messages of recent chats and
     count each `messagetype` and each `properties` key with its value type,
     plus one example per shape with values replaced by their type. No
     message text, names or links, so the output is safe to share.
   - Review the `is_chat()` / `is_deleted()` filter with what it shows.
     Done: see "Known issue" above.
   - Check whether the Teams media service offers reduced versions of
     images (thumbnails), for the preview experiment.
1. **Sync foundations**
   - Tests for `sync.rs` (cursor and window logic is pure). Done:
     `ChatSync::apply` holds the logic, `tick` only does the requests.
   - Widen `sync::Event` beyond `NewMessage`: `Edited`, `Deleted`,
     `ReactionsChanged`, `ReadElsewhere`, later `Typing`. Done (Typing
     waits for Trouter): `Changed { change: Edited | Deleted | Reactions }`
     and `ReadElsewhere`. The service filters messages by `version` (time
     of the last change), so edits and reactions on old messages come
     back with their old id; the cursor follows versions, and
     `lastUpdatedMessageVersion` on the conversation says whether its
     messages need fetching at all. The TUI's reload of the open
     conversation went from every 3 ticks to every 12, as a safety net.
   - Compact message struct, designed from the inventory.
2. **Disk cache (SQLite)**
   - Status (2026-12-13): write-through, chat list and conversations from
     disk first, paging from disk then the service, closed conversations
     out of RAM, sync cursor kept between runs. Holes are tracked per
     conversation as a "chain" (complete from `floor` to the newest
     message, plus the link below it): a latest page that does not reach
     the cached messages, or a full sync page, starts a new chain.
     Binary 5.2 → 7.4 MB; TUI RSS about 16 MB opening and scrolling a
     247-message chat from disk. Backfill running (on by default,
     `--no-backfill`, `ttuyrmsh backfill`). Disk: 0.63 MB per 1000
     messages (schema 3: conversations by number, deflate with a fixed
     dictionary of field names; was 1.01 compacted; rowid tables,
     `WITHOUT ROWID` had tripled it). A schema 2 file is converted in place
     (82k messages: 3.3 s). The backfill pages the whole chat list first.
   - `~/.local/share/ttuyrmsh/cache.db`, mode 0600, small page cache, no
     mmap.
   - Conversations, messages (raw compressed + compact columns), names,
     sync cursor.
   - In memory, only the open conversation's window.
   - A versions table: when `version` changes or a message is deleted,
     the previous raw JSON is kept instead of overwritten. Only versions
     the sync saw exist (two edits between polls lose the middle one;
     Trouter makes that rare; backfilled history has final versions only).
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
     Done without the size (the message does not carry it): a click opens
     the share link in the signed-in browser window.
   - Download streamed to disk with a SharePoint token
     (`Session::token_for`), same rules as `media.rs`: the token only goes
     to Microsoft hosts. Opening in the browser is the fallback. Done
     (`share::download`, the ⤓ on a file and `d` in Shared): a Graph token
     finds the item, the bytes come from its pre-signed address with no
     token, written to Downloads as they arrive (a `.part` file renamed at
     the end); checked byte for byte with a 300 KB file in Notes.
   - Whatever the inventory confirms: importance, missed calls, activity
     lines, policy blocks, received mentions. Done: activity lines (members,
     topic, picture, pins, apps), calls started/ended/missed, recordings
     (clickable) and transcripts; bot cards as text with their links.
     Importance (❗ IMPORTANT, ❗❗ URGENT on the bubble) and received
     mentions (`@` on the chat's row, a desktop notification even when
     muted) were done with the inventory. Policy blocks: none in the
     304,764 cached messages (no `policy`/`violation`/`dlp` property), so
     their shape is unknown and nothing is drawn for them (Open questions).
   - Call history: the `48:calllogs` system conversation (hidden today as
     `ConversationKind::System`) plus `Event/Call` messages. Done: 📞 Calls
     under ⏰ Reminders lists the last 100 (each a `call-log` property:
     direction, state, two-party or group, start, connect and end): missed
     in red, duration or "no answer", Enter opens the chat with them (or
     the group's). The calls inside a chat were already its `Event/Call`
     lines. Left out: calling back (calls are out for now).
   - **Tables drawn as tables.** Today each row is a line with cells split
     by `│`, so columns do not line up. Compute column widths, draw
     borders, fit the bubble width (wrap or cut cells that do not fit).
     Done: box-drawn grid, header rule, widest columns narrowed first and
     cells wrapped; rows as text with │ when even 3 columns a cell do not
     fit.
   - **GitHub Flavored Markdown as the rule for sending.** Same syntax as
     GitHub: tables, strikethrough, fenced code with a language, autolinks,
     nested lists, headings, task lists. What Teams cannot show degrades
     plainly (a task list becomes a list with ☐/☑). Consider replacing the
     hand-written `html::from_markdown` with `pulldown-cmark` (GFM
     extensions built in) and use GFM spec examples as tests. Sending
     tables comes with it. Done with `pulldown-cmark` (our own HTML from
     its events, chat rules kept: line breaks, quotes end at the next
     plain line, `---` is always a rule). Binary +0.5 MB.
4. **Edit and delete own messages**, shown both ways through the new
   events. Done: `e` puts the text in the input box as Markdown (a reply
   keeps its quote; mentions and images cannot come back, and it says so), `d` twice deletes; both
   show at once and are undone if the server refuses. Also
   `ttuyrmsh edit/delete <chat> <id>`; `send` prints the new id.
   - **Edit history with a diff.** On a selected message, a key shows its
     versions with date and time and a word-level diff between them,
     computed on demand for that one message. Deleted messages show
     "message deleted" and open the same history. Done: `h` (or the
     button) opens the versions under the message; versions that only
     changed reactions are skipped; text the sync never saw says so. An
     edit made here keeps the text before it (`Cache::keep_version`), so
     editing right after sending, before the sync saw the message, still
     has its history. Your own deleted messages are hidden (others' stay
     as "message deleted", their history in the ⋯ menu).
   - **Reactions:** one "+ react" button opens every emoji under the
     message, searchable by name. Keys sent: a Teams name seen in real
     reactions, else a code point key seen, else `<code points>_<name>`
     made the same way (to confirm in Teams that those show).
5. **Sending attachments**
   - **Toolbar above the message box**, like Teams': formatting (bold,
     italic, code, list, quote, link, insert table), attach, and later AI
     help and scheduled send. Clickable, each button with its shortcut;
     icons only on narrow terminals. Done: one row above the box (B I S
     code, list, numbered, quote, link, table, image, preview); formatting
     goes into the draft as Markdown, so the Write tab shows what was done.
     **Replaced** by the rich text box below.
   - **Message actions as in Teams**: under the selected message a bar
     (quick reactions, ☺+, ❝ reply or ✎ edit on yours, ⋯); the ⋯ menu has
     forward (one or several, picked with boxes), copy link, copy text,
     save, remind me, delete, pin, mark as unread, history. Done. Mapped
     from HARs of Teams web (2026-12-14), reduced locally:
     - pin: `PUT /v1/threads/{id}/properties?name=pinnedItems`, the whole
       list as a JSON string `[{"itemId", "itemType": "Message"}]`, newest
       first; read from `GET /v1/threads/{id}` `properties.pinnedItems`
       (Notes too). The `PinnedItemsUpdate` event does not say what.
     - remind me: `PUT /v1/users/ME/conversations/{id}/rcmetadata/{msg}`
       `{"r": <when, ms>, "mid": <msg>}`; Teams reminds in its activity
       feed (the `48:reminders` stream).
     - reminders panel (HAR of 2026-12-14): the same PUT moves one (`r`
       again), `{"r": 0}` marks it done, `{"dr": true}` removes it. The
       list is `GET /v1/users/ME/conversations/48:reminders/messages`:
       one `reminder` activity per message (`sourceThreadId`,
       `sourceMessageId`, `messagePreview`, `sourceUserImDisplayName`),
       `properties.duedate` and `completeddate` (0 while open); removed
       ones leave it. A done one may have nothing left on its message
       (`dr` answers 404 RcmNotFound): Teams then sets
       `isReminderDeleted` on the stream entry, `PUT
       /v1/users/ME/conversations/48:reminders/messages/{entry}/properties?name=isReminderDeleted`
       `{"isReminderDeleted": "true"}`, and the list skips such entries.
       In the panel: Overdue, Upcoming, Done as Teams' chips. Done.
     - mark as unread: not the read marker (moving it back is ignored) but
       `consumptionHorizonBookmark` = "<msg id - 1>;<now>;<cmid>"; cleared
       to "0;<now>;0" when the chat is opened (we do it too: the read
       marker alone does not move when already at the last message).
     - forward: `POST /v1/users/ME/conversations/{source}/messages/forward`
       `{"targetThreadIds", "messageIds", "templateId":
       "basic_forward_message_template"}` (optional `additionalMessage`,
       a comment). One new message per target, a Forward quote per message
       and `originalMessageContext{,1,2…}` set by the server, so the
       original sender shows as in Teams. At most 5 messages a call (6
       with a comment; a 6th without one fails with 500): more are sent in
       batches of 5, in order, as Teams' 5-message limit would not let.
       `additionalMessage` is a whole send body (`content`, `messagetype`
       "RichText/Html", `contenttype`, `clientmessageid`), not text: the
       comment lands in the same message, above the Forward quote.
       `originalMessageContext` also has `originalSentTime` (and
       `originalThreadId`, `messageId`): the GUI's forward card shows ↪,
       the author and that date, as Teams. The GUI's forward dialog is
       Teams': recipients as chips (chats, and people found in the
       directory, their 1:1 made when needed), an optional message, the
       preview.
     - saved: `48:saved` keeps one record per message, turned from
       `saved` to `unSaved` a few seconds after it is taken away (the
       list reread at once still has it; taking it away again is a 404
       `RcmNotFound`, now taken as done). The GUI keeps it out of its
       list meanwhile, as the TUI did. The stream pages (backwardLink):
       up to 4 pages are read.
     - emoji out as Teams': text emoji become Teams' own pictures
       (`<span class="animated-emoticon-20-{id}"><img itemtype=".../Emoji"
       itemid="{id}" src="…/emoticons/{id}/default/20_f.png" alt="🙂">`)
       on send, edit, scheduled send and a forward's comment, for the
       ids known: Teams' classic names and code point ids seen in
       messages (`emoji_ids.rs`, made from what Teams sent; themed ones
       such as "50th_smile" left out) and the reactions' code point keys.
       Not in code, nor an emoji with a skin tone or ZWJ after it. Tried
       in Notes: they come back as 4 Teams emoji.
   - **Rich text message box, as in Teams.** One line until you format;
     the format button (`Alt+X`) opens a toolbar on top (B I U S, lists,
     highlight, font color, quote, link, code block, ⋯ more, 🗑 discard).
     Buttons at the right: format, emoji, attach (choose files with the
     system dialog, or paste an image), send. Enter as in Teams (sends on
     one line, new line while formatting). Text is edited formatted, no
     Markdown: `draft.rs` (core) keeps chars, marks and line blocks and
     turns them to and from Teams HTML; `composer.rs` edits and lays it
     out; `tui/msgbox.rs` draws the box, menus and popups. Teams' typing
     shortcuts (`**x**`, `- `, `> `, `#`, ```` ``` ````+Enter, `---`+Enter).
     Tables: insert, Tab between cells (a new row at the end), insert and
     delete rows and columns. Font colors and highlights use Teams'
     palettes (any other color goes to the nearest), and received ones
     show in the bubbles (grays, black and white left to the theme). Done.
   - ~~Message box tabs~~: the Preview tab went with the rich text box,
     which already shows the message as it will look.
   - **Message box tabs** (before the rich text box): Write · Preview, later · Claude (the talkback,
     step 11). Preview shows the message exactly as its bubble will look,
     reusing the same Markdown → HTML → bubble path used for sending and
     receiving. Switching tabs never sends anything. Done (`Ctrl+P`; the
     tabs are in the box's title, keys keep editing the draft).
   - Images first (Teams media service, the `amsreferences` field).
     Done: `upload.rs` (the service wants `x-ms-client-version`), `send
     --file`, and in the TUI `Alt+V` (clipboard: PowerShell on WSL,
     wl-paste/xclip elsewhere) or files dropped on the terminal. Only
     paths stay in RAM; the bytes are read when sending.
   - Then files: upload to the user's OneDrive ("Microsoft Teams Chat
     Files"), grant access, send the reference. Large files in chunks.
     CLI: `ttuyrmsh send 3 --file build.log`. Done (`share.rs`, Graph):
     the folder is found by name (Teams names it in your language), a
     name in use gets a number, over 4 MB goes in chunks, and the link is
     the one Teams makes: people in the organization can edit (the user's
     choice; Teams' own history showed the same `edit`/`organization`
     link). The `files` entry copies Teams' (`id` is the SharePoint
     `listItemUniqueId`, `shareId` the link's permission id).
6. **Trouter push** instead of polling every 5 s (`tui.rs` `POLL`): less
   traffic, real time, and it unlocks "typing…". `sync.rs` already expects
   Trouter to only decide when to tick. Done (`trouter.rs`): allocate
   (`go.trouter…/v4/a`), socket.io v1 handshake, WebSocket, login with an
   ic3 token (`user.authenticate`), registration (`TeamsCDLWebWorker`,
   one endpoint id per installation, kept in `endpoint_id`). Every pushed
   event wakes the sync (a message sent from elsewhere shows in ~0.5 s);
   polling drops to every 30 s while push is up, back to 5 s (and "push
   off" on the status bar) while it is down; reconnects with backoff.
   "Ana is typing…" shows in the message box title. Your own typing goes
   out too (`Control/Typing` every 4 s while the draft changes,
   `Control/ClearTyping` when it is emptied or you switch chats; not for
   edits, `/commands` or chats not made yet). `ttuyrmsh watch` uses push
   as well (`trouter::keep_up`, shared with the TUI), on its own endpoint
   id (`endpoint_id_watch`) so a TUI open at the same time keeps its
   connection.
   - Incoming call notification ("Ana is calling"), with a key that opens
     the call in the browser to answer. Starting a call opens a Teams call
     link the same way. The browser costs RAM only during the call.
     Partly done: a call someone starts in a chat (its `Event/Call`
     "started" line: group calls, meetings starting) gives a desktop
     notification and "📞 Ana started a call · Alt+J join in the browser"
     until its end comes (10 min at most); `Alt+J` opens the meeting or
     the chat in Teams web. The ring of a 1:1 call is not a chat message:
     Teams web registers its calling stack with Trouter on its own (not in
     the startup bundles; `trouterAuthUrlSuffix` names `/NGCallManagerWin`
     for the desktop app) and what it pushes when someone calls is only
     seen with a real call (Open questions). Starting a call: not done
     (calls are out for now).
7. **Sending mentions** (with autocomplete in the message box), including
   people who are not in the chat: Teams allows it as a reference ("talk
   to @Ana"), shown with a badge and without adding them; autocomplete
   searches the whole organization. Done for people already known
   (this chat's members first, then every name the cache has); editing
   keeps a message's mentions. Someone outside the chat goes as a shared
   contact card (`mentionType: "share-contact"`, the 🪪 span Teams sends),
   which is what Teams itself does. The whole organization is searched
   too (middle tier `users/searchV2`, the "new chat" search; 2+ letters,
   one question at a time, answers kept per query). **New
   chats and group management**: start a 1:1 or group chat (people
   search), rename a group, add and remove members, list members with
   their role, leave a group. Done: `n` in the list (organization
   search); a 1:1 has a known id (`19:{a}_{b}@unq.gbl.spaces`, the two
   object ids in order) and is made by its first message; a group is made
   (`POST /v1/threads`, everyone Admin as Teams does) right before its
   first message, so nothing exists until something is sent. Group
   commands in the message box: `/rename`, `/add @…`, `/remove @…`,
   `/members`, `/leave` (Enter twice), and a people panel like Teams'
   (`Ctrl+G` or the header button): presence, rename, add with search,
   remove, leave, Enter on someone opens the 1:1. Roles: done as far as
   they tell people apart. The thread has each member's role, but Teams
   makes everyone Admin (all 25 recent groups and meetings), so the panel
   shows "· organizer" on a meeting's organizer, and the thread's role
   only in a chat where not everyone has the same. Changing someone's
   role: not done (it touches other people). A group's picture, as
   Teams' "Change avatar" (GUI: the camera over the header's picture, or
   the group's menu): Teams' 35 illustrations, an emoji on lavender, or
   one's own PNG/JPEG up to 4 MB, cut to a square JPEG under 16 KB, sent
   as an `avatar/group` media object and set as the chat's `picture`.
   Proven live in a group with only the user in it. Not done: the
   collage of members' faces Teams shows for a group without a picture
   (ours shows an icon); the TUI.
8. **Search**: local first with SQLite FTS5 over the cache filled by the
   backfill (instant, no network, no new token), server search for what
   was never downloaded. Local done: a contentless FTS5 table (`search`, the
   text stays only in the compressed `raw`; accents ignored), filled as
   messages are stored and, for what came before, in steps at start
   (305k messages: 7.5 s, +10% file size; a search takes ~6 ms). `Ctrl+F`
   in the TUI, `ttuyrmsh search` in the CLI. Server search done: the
   request Teams web's search box sends (`POST
   substrate.office.com/searchservice/api/v2/query`, entity `Message`,
   source `Teams`, a Substrate token from our own login), one chat with
   `AND ClientThreadId:"…"`, paged by `from`. In the search panel
   `Ctrl+S` asks it (each press the next 25; nothing goes out before):
   its results join the cache's, newest first, ☁ on the ones the cache
   did not have, Enter opens them as any other (older pages load until
   the message is there). `ttuyrmsh search --server` in the CLI. A
   result's text is Microsoft Search's preview (plain, ~130 chars).
   **Adaptive cards** rendering. Done, from what the cache holds (995
   cards: 10k TextBlocks, 4k ColumnSets, 2.9k Images, 1.7k links, 900
   Submit/Execute buttons): besides bots' `Media_Card`, the cards a
   message carries in `properties.cards` (982 messages, ~40 of them with
   no text, blank before) now show under its text: TextBlock Markdown,
   bold when it stands out, each ColumnSet on one line ("Status ·
   open"), images with alt text as 🖼 links, hidden parts left out, links
   as links and the buttons that only work in Teams named on one line;
   voice messages (🎤 1:05), code snippets (language and lines: the code
   is in AMS) and Loop components (a link). A link preview the sender
   hid stays hidden. Left out: pressing a card's buttons.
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
   - Done, on Microsoft Graph instead of a HAR: the token our login gets
     for Graph already has `Calendars.ReadWrite`, and `calendarView`
     carries all the mapping asked for (attendees and responses, location,
     body preview, recurrence as occurrences, join link, all-day, `showAs`
     for out-of-office, the reminder). `calendar.rs` reads a range (paged,
     in UTC), answers (`accept`, `tentativelyAccept`, `decline`, with an
     optional comment, the organizer told), makes Teams meetings
     (`isOnlineMeeting`, `teamsForBusiness`) and deletes your own. Events
     go to an `events` table of the cache (made when missing, nothing
     else touched) and the agenda reads it first, so it shows before the
     network answers; it keeps the days around today in memory and loads
     a week more when the selection nears an end, Graph again every 5 min.
     - Agenda pane on the right from 130 columns (F3 shows and picks it,
       F3 again hides it; Tab from the conversation goes there), the
       one-line strip above the chat when narrower: today, tomorrow and
       the days after, free time of 30 min or more as one line, the red
       "now" line, ✓ ? ✗ · for your answer, ▶ on what is under way,
       cancelled ones struck through, the selected one's length,
       organizer and place under it; starts on the meeting under way or
       next. All-day events keep their own date (midnight UTC is the day
       before here) and show on each of their days.
     - Keys: Enter opens the meeting's chat (Outlook on the web when it
       has none here), `j` joins in the browser, `a`/`t`/`d` twice to
       answer (`A`/`T`/`D` with a message), `x` twice deletes one of
       yours (says how many people it cancels for), `n` a new meeting
       (title, when as "15/12 14:00", "tomorrow 9:30" or "14:00",
       minutes, and e-mails or "chat" for the open chat's people). Clicks
       and the wheel work. `Alt+J` joins the meeting under way or within
       15 minutes (after a call that just started in a chat).
     - The reminder: a desktop notification and the status line at each
       event's reminder time ("📅 Daily in 5 min · Alt+J join").
     - `ttuyrmsh agenda [--days N] [--json]`: from now on, with join links
       and each meeting's chat id, for agents.
     - Checked here: reading (two weeks, ~60 events), the pane, the strip,
       and making a meeting with nobody in it, in the past, deleted after.
       Not tried here: answering an invitation and joining (the organizer
       and the others would see it; Open questions). Left out: proposing a
       new time, attendee availability when making a meeting, editing a
       meeting, the event's full body and attendee list, working hours.
10. **`ttuyrmsh mcp`**: an MCP server over stdio for Claude Code and other
    agents, with write access from the start. `claude mcp add ttuyrmsh --
    ttuyrmsh mcp`; then a session can be asked to "tell the backend group
    the deploy is done" or "what did Ana ask yesterday?".
    - Tools: list and read chats, local search, send and reply, react,
      download attachments to disk (agents read them by path), agenda and
      join links, and drafts (see step 11).
    - Each agent session starts its own `ttuyrmsh mcp` process: keep it
      small, share the SQLite cache (WAL: many readers, one writer), and
      lock `session.json` so two processes never refresh the token at
      once.
    - Done (`mcp.rs`, no new dependency: JSON-RPC 2.0 a line on stdio,
      `initialize`, `ping`, `tools/list`, `tools/call`; a tool's failure
      is its answer with `isError`). Tools: `list_chats`, `read_chat`
      (oldest first, Markdown, ids, replies, file names), `search_messages`
      (cache, or `server: true` for Teams' own search), `send_message`
      (Markdown, `reply_to` quotes as Teams does), `react` (a Teams name
      or any emoji, `remove`), `download_file` (to Downloads, answers the
      path), `agenda` (join links and chat ids), `whoami`. A chat is its
      id, "me" (Notes) or part of its title (accents ignored; several
      matches are listed back). The login: `session.lock` is held while
      one process renews, and the other processes take what it saved
      instead of renewing again. 17 MB RSS after listing, searching and
      reading. Checked through stdio against the real account, writes in
      Notes only (sent, replied, reacted, deleted). Drafts wait for step
      11.
11. **AI help**, through Claude Code in non-interactive mode (`claude -p`):
    the user's own login, no API key, and the process only lives while it
    answers.
    - **Summaries** of a chat: the last N messages or the last N
      hours/days, from the TUI and through the MCP.
    - **Message box help** from the toolbar: rewrite, shorten, change the
      tone, translate.
    - **Talkback to Claude** (like a singer's talkback button: the voice
      goes to the crew, not the speakers). Typical case: a question in a
      chat that needs checking the read replica and the code before
      answering, or deciding whether a fix is needed.
      - The talkback is a mode of the message box (step 5): "→ Ana"
        (Teams) or "→ Claude (only you see
        this)". The two modes must never be confused: different border
        color and label, and Enter in Claude mode never sends to Teams.
      - Claude's lines and the user's talkback lines appear inside the
        conversation as private bubbles with their own style (marked
        gutter, dimmed, not in either bubble lane), stored only in the
        local cache, never sent. One key hides them all. The chat list
        marks chats that have a talkback thread.
      - A reply Claude proposes for the chat shows as a draft bubble with
        actions: use (moves it into the Teams box to edit and send),
        discard. Only the user sends.
      - Behind it, one Claude Code conversation per chat, resumed each
        turn (`claude -p --resume`), run in the project folder linked to
        the chat, so it has the repo and whatever that project gives it
        (read replica access included). It reads the chat through the MCP
        (step 10); images and files go to disk and are read by path. The
        process lives only while it answers.
      - Permission prompts: `claude -p` cannot ask, so either the project
        pre-allows read-only tools, or the MCP implements Claude Code's
        permission prompt tool (`--permission-prompt-tool`) and the
        approval shows up in the talkback lane.
    - Drafts live in the cache; the TUI shows "draft from Claude" on that
      chat, also when they come from an agent session through the MCP.
    - Agents notifying the user through Teams (`ttuyrmsh send me`), e.g.
      a Claude Code hook when a long task ends.
    - Done (`ai.rs`, `tui/talkback.rs`; `TTUYRMSH_CLAUDE` names another
      command). Summaries: ⋯ › "✦ Summarize with Claude" (the last 80),
      `/summary 50`, `/summary 6h` or `/summary 3d` in the talkback (the
      cache's messages and what came since, 400 at most), and
      `summarize_chat` in the MCP (`messages` or `hours`, one page of
      200); `claude -p --tools "" --no-session-persistence`, the answer a
      private line. Message box: a ✦ button on the toolbar, also under ⋯
      and on Alt+R: clearer, shorter, more formal, more casual, to English,
      to Portuguese; the draft is replaced as one step Ctrl+Z undoes.
      Talkback: Ctrl+T in the box, a purple bold border and "✦ → Claude ·
      only you see this"; Enter there never sends, and no "typing…" goes
      out while in it; another chat turns it off. Lines live in a
      `private` table in the cache, drawn across the pane with a marked
      gutter (yours, Claude's, a proposed reply); F4 hides them all; the
      list marks a chat with a talkback (dim ✦) or a waiting reply (bold
      ✦). A reply is what Claude writes between `<reply>` tags: selected,
      Enter puts it in the Teams box, Delete drops it, y copies. One Claude
      Code session per chat (`--session-id`, then `--resume`), in the
      folder `/dir <folder>` links to the chat (else where ttuyrmsh
      started), `/new` starts over; it reads through `ttuyrmsh mcp`
      (`--mcp-config`; since 2026-12-16 with your other MCP servers and
      auto mode, see the GUI's talkback below) with the read-only tools and
      Read/Grep/Glob pre-allowed and `send_message`, `react`, `save_draft`
      refused. Drafts: `save_draft` in the MCP puts an agent's reply in the
      same lane. `ttuyrmsh send me` was already there. Left out: approving
      a tool from the talkback lane (`--permission-prompt-tool`); what a
      project allows in its own settings is what Claude can do beyond
      reading.
12. **Our own layer** on top of Teams, local only (SQLite, not synced to
    other devices, invisible to others):
    - **Nicknames** for people and groups, shown in the list and bubbles,
      found by search and filter along with the real name. Mentions
      accept the nickname, but the message carries the real name and id.
    - **Tags** on people (their profile), on groups and on meetings (a
      recurring series at once): everyone in billing gets `#billing`.
      Filters follow the people: `/#billing` finds the tagged groups and
      the 1:1 chats with tagged people; the agenda highlights meetings
      tagged or attended by tagged people. A tag also works as a mention
      group: `@#backend` mentions the tagged people who are in the chat;
      tagged people outside the chat are left out.
    - Done, nicknames and tags (`tui/own.rs`, an `own` table in the
      cache). A chat's ⋯ (or `m`) › "Nickname for them / this chat" and
      "Tag them / this chat" (a 1:1 sets them on the person); in the
      people panel, `n` and `#` on someone. The nickname lives in `Names`,
      so the list, titles and bubbles show it; the filter finds the
      nickname or the real name; a mention is found by either and carries
      the real name. `/#billing` keeps the tagged chats and 1:1s with
      tagged people; `@#billing` offers each tag with how many it reaches
      in the chat and mentions them all; the people panel shows a
      person's tags; the agenda shows a meeting's tags (its chat's, shared
      by a series, and those of tagged attendees, matched by name) after
      the subject. `@#tag` tried by the user in a real group chat
      (2026-12-15).
    - **Saved with a due date**: a status with the date (due soon, due
      today, overdue) on each saved item, overdue items at the top of 🔖
      Saved, `ttuyrmsh saved --due` on the CLI. No notifications.
    - Done, due dates (`due.rs`; kind "due" in the `own` table, key
      "chat/message"). `t` in 🔖 Saved types one: today, tomorrow, a
      weekday (English or Portuguese), +3d, +2w, 20/12, 2027-01-10; empty
      takes it away. Each card shows "⏳ overdue 2 days" (red), "due
      today", "due in 2 days" (within 3) or "due 20/12"; overdue cards go
      first; the list's 🔖 Saved row counts the overdue ones. `ttuyrmsh
      saved` lists what is saved, `--due` only the dated ones, by date,
      `--json` for agents.
    - **Scheduled send** with Teams' native scheduled send (to be
      mapped): it sends with the computer off. Shown in the toolbar.
      Done (`scheduled.rs`, `tui/schedule.rs`), mapped from a HAR of Teams
      desktop: a POST to `{chatsvc}/v1/users/ME/drafts` with `draftType
      "ScheduledDraft"`, `draftDetails.sendAt` (ms) and `innerThreadId`
      the chat (Notes: its real thread, `threadProperties.originalThreadId`,
      not `48:notes`), the message inside; the answer's
      `OriginalArrivalTime` is its id; DELETE `/drafts/{id}` cancels; a
      sent or cancelled one stays listed a while with a `deletetime` and
      no content. Alt+W or ⏱ in the box opens a menu, as Teams' dialog: in
      1 hour, tomorrow at 9 or 14, Monday at 9, or a day and time picker
      (↑↓ change, ←→ day/time; 120 days at most; typing a time was found
      confusing, 2026-12-15), then Enter schedules instead of sending.
      What waits is a bubble of yours at the end of its chat, "⏱ tomorrow
      09:00" for its time (a marked line was found ugly, 2026-12-15);
      selected, only ✎ and ⋯ (Edit, Delete), as Teams: `e` puts it in the
      box, Alt+W changes its time, Enter saves (Teams' PUT on
      `/drafts/{id}`: the same body with the draft's id, `edittime` and
      `version`); `d` twice cancels it. `ttuyrmsh send CHAT --at WHEN TEXT`
      and `ttuyrmsh scheduled [--cancel ID] [--json]`. Tried in Notes:
      scheduled, listed, changed (text and time), cancelled, and one
      delivered on time (Teams web
      neither offers nor shows scheduled send in Notes; desktop and other
      chats do). Left out:
      attachments, replies in a channel thread (`;messageid=`), a new
      chat's first message.

## GUI parity

The GUI (`crates/ttuyrmsh-gui`) does what the TUI does; the goal set on
2026-12-15. Logic lives in the core; what only one front-end had moves
there when the other needs it. Checked items are done in the GUI.

- [x] Chat list from the cache, live sync and push, typing (in and out)
- [x] First start (2026-12-17): the chat list at once (it waited for new
      messages to bring each chat), then the history behind, as the TUI:
      each chat's latest page, newest chats first, then the older ones.
      Not yet in the GUI: how much of it is in ("history 63%")
- [x] Conversation window from the cache, paging both ways
- [x] Send (echo, retry), mark read on open and while focused
- [x] Images in messages: Teams' thumbnail through the app's `media://`
      scheme (the token stays in Rust), lazy; the original opens on a click
- [x] Files: cards, download and open
- [x] Thread and call events as quiet lines (wording now in the core);
      meeting Join
- [x] Reactions: chips toggle, quick reactions on hover
- [x] Emoji with Teams' own pictures, in messages, reactions, the box and
      the picker (its groups, search in the user's language, skin tones),
      and `:smi` in the box (`teams/src/emoji.rs`, `ui/emoji.js`). Each
      picture is fetched when it first shows (~2 KB) and kept in the cache
      folder; memory is the same as with the system's glyphs
- [x] The organization's emoji in messages too (`CustomEmoji`)
- [x] People's photos and groups' own pictures, over the initials
      (`teams/src/photos.rs`, `putPhoto` in `ui/app.js`): 64×64 from Graph
      (~2 KB), 240×240 on the profile; only those near the screen are
      fetched, and kept in the cache folder (a person's asked for again
      after 7 days). Memory at the first screen, offline, 7 photos in
      it: 259 → 263 MB PSS (3 runs each)
- [ ] GIFs and stickers in the picker
- [x] Message menu: reply, edit (also ↑ in an empty box), delete, forward,
      copy text and link, save, pin, remind, mark unread, edit history
- [x] A mention loses any word of the name, whole words only, as in Teams
      (a chip for each word, sent as one mention; the TUI only the last)
- [x] Pasting as in Teams (2026-12-17): an image (a screenshot, or an image
      file copied in the file manager) goes in the text at the caret and is
      sent there; other copied files are attached. WebKitGTK shows the page
      none of it, so Rust reads the clipboard (`paste.rs`). Editing a message
      keeps its images (they became the word "image") and takes new ones.
      Files dropped on the window go the same way. Not yet: in the TUI a
      pasted image still goes at the end (Alt+V)
- [x] Composer: formatting, mentions, attachments (files, pasted images),
      scheduled send, drafts kept per chat, emoji
- [x] The rest of Teams' formatting bar: highlight, font color and size,
      headings, indent, rule, tables (grid, rows and columns, Tab), undo
      and redo (`ui/format.js`; `gui/src/marks.rs` turns styles to classes)
- [x] Code as Teams' two: inline, and a block with its language, colored
      as written (`teams/src/code.rs`; the colors go in the message)
- [x] Chat list: sections (Teams folders, collapsible), the Unread /
      Chats / Meetings chips, a filter by name or #tag (hidden chats only
      when filtering), the chat menu (read, unread, move to and remove from
      a section, mute, hide, nickname, tags, copy link), and a section's
      own menu, as Teams' (its ⋯ under the mouse, or a right click): all
      or unread only, custom order or most recent, rename, remove. They
      are kept in Teams, so they follow to its own apps. Sections and
      groups take an icon of your own from a set of Phosphor's, only on
      this computer, where Teams has an emoji or a picture. In a
      section in custom order, a chat is dragged by the dots at its left
- [x] Conversation: "↓ N new" when scrolled up, the "new messages" line
      (opening there), a click on a quote goes to it (older pages load
      until it shows), "Seen" (every 30 s while focused), who reacted (the
      chip's tooltip), the Shared tab (`shared.rs`, now in the core)
- [x] Older history from the service when the cache runs out (the disk
      down to the chain's floor, then Teams' pages, which the cache keeps)
- [x] Search: the cache as you type (all chats or the open one; Ctrl+E,
      Ctrl+F), Teams' own search on demand (Ctrl+Enter, paged); a result
      opens its chat at the message
- [x] Calendar: on the right, as the Teams app's agenda (a week strip, the
      days, the meeting on now as a card with Join); an event's details:
      answer (with a message), its people and their answers, its chat,
      Outlook, delete; a new Teams meeting with invitations. Now is marked: a red line
      between two events, with how long to the next, or a dot down the bar
      of the one going on, with until when; what is over is dim
- [x] English, Portuguese and Spanish; light, dark or the system's theme
- [x] Settings, as Teams': language, the calendar pane, theme, chat density,
      zoom (Ctrl+= / Ctrl+-), notifications (all, @mentions, off; preview;
      meeting reminders; quiet on Do not disturb), shortcuts, about
- [x] Keys: Alt+↑↓ the previous or next chat, Ctrl+Alt+G a chat by name,
      Ctrl+E / Ctrl+F search, Ctrl+N a new chat
- [x] Calls: the call log; a click opens the chat
- [x] Saved (with our due dates), Reminders (done, later, remove), and
      scheduled messages at the end of their chat (edit, cancel)
- [x] People: new chat (Ctrl+N; a group is made with its first message),
      the profile card (an author's name, a 1:1's title), presence under a
      1:1's title, a group's members (add, remove, rename, leave), your
      status and status message. Read paths checked on the account; the
      writes others see (groups, status) only through the TUI's same core
- [x] Desktop notifications (`notify::desktop_notify`, now in the core):
      messages from others (a muted chat only for an @ to you; not the
      chat in view while focused), calls started, meetings at their
      reminder; `TTUYRMSH_GUI_NO_NOTIFY` turns them off (bench/gui.py does)
- [x] Activity (2026-12-17): the bell by your picture, with a panel under it
      (`feed.rs`, `ui/activity.js`). The `48:notifications` stream holds an
      entry per mention, reaction, reply or calendar change
      (`properties.activity`, as `48:reminders`); one is written again as
      more react (same id, a new `activityTimestamp` and `count`). The
      sync's chat list brings the stream's `version`, so nothing more is
      polled: the feed is read at start and when that moves. The bell
      counts what came since you last looked, here or in Teams (its
      `consumptionhorizon`'s second field). Its mentions not seen yet are
      also a quick view over the chats, in Saved's column; with none, the
      view goes away, as in Teams
- [x] The chat list and the calendar go up to the window's top (the search,
      the bell and your picture are over the conversation) and fold to
      strips, each with its button in its header. The chats' strip has
      Mentions, Saved, Reminders and a button per section with its unread count: its
      chats come out beside it under the mouse. Dragging a column well past
      its least folds it, and its strip's line brings it back (`panes.js`).
      The calendar's has the events from today by their times, more as it
      is scrolled, with now between two of them or down the one going on,
      and a card under the mouse
- [x] AI (`ai.rs`, now in the core): a summary of the chat (its menu:
      80 messages, 24 hours, 7 days) kept as a private line, shown at the
      chat's end with the TUI's own (talkback, drafts: use, copy, remove);
      the composer's rewrites (✦), undoable with Ctrl+Z. The talkback,
      as the TUI's (`ai::talk` in the core, both use it): Ctrl+T or the
      ✦ menu's first item turns the composer purple with "→ Claude · only
      you see this"; Enter there never sends, no "typing…" goes out, Esc,
      the ×, Ctrl+T or another chat turns it off. `/dir`, `/new` and
      `/summary` work there too. Claude reads through `ttuyrmsh mcp` (the
      TUI's program, next to ttuyrmsh-gui or on the PATH); a reply it
      proposes is a draft whose "Use in the box" moves it to the composer.
      The list marks a chat with a talkback (dim ✦) or a reply waiting.
      Left out: F4's hiding (Remove drops a line)
- [x] The talkback as able as a new Claude Code session in the chat's
      folder (`/dir`, or `/dir all` for every chat without one): your
      shell's `claude` (`$SHELL -l -i`, so a wrapper choosing the account
      applies), without what the session ttuyrmsh started from passes down
      (`CLAUDE*`, `GIT_CONFIG_*`, `GH_TOKEN`); the folder's and your MCP
      servers along with `ttuyrmsh mcp`, the folder's settings, CLAUDE.md
      and skills; Claude Code's auto mode for what would ask (sending,
      reacting and saving drafts to Teams stay refused). A session another
      account or folder doesn't know starts again
- [x] Frames instead of a chat-wide talkback (2026-12-16): a conversation
      with Claude is about some of the chat's messages. Opened on one
      (GUI: the ✦ in its hover bar or ⋯ menu, Ctrl+T on the last; TUI: `t`
      on a selected message, Ctrl+T in the box), it starts with that
      message alone and you pull its edges (GUI: drag the top or bottom
      handle; TUI: `[` or `]` on another message). Each frame is its own
      Claude Code session; the framed messages go with the first question
      and again when the frame changes. Its lines sit under its last
      message, inside the frame: the GUI draws a box with bubbles and a
      small box of its own (the main box stays Teams'); the TUI a bar along
      the lines, and the main box talks to the active frame (purple, Esc
      leaves, `/close` closes it). Cache: a `frames` table and a `frame`
      column on the private lines; lines in no frame (summaries, an agent's
      drafts, the older talkback) stay at their time
    - [x] Stop and watch it: each ask runs in a process group of its own
      (setsid), stopped as a whole (the stop button, Esc). A frame's ask
      streams (`--output-format stream-json --verbose`): the tools Claude
      calls show as they come (GUI: the steps and the time under the
      question; TUI: the last step in the box's title). End: a frame's
      "End" (TUI: `/end`), or the chat's menu "End conversations with
      Claude" (TUI: `/end all`): all its frames and lines go, and the
      mark in the chat list.


- **Benchmark against Teams web**, same machine, same chats: start-up
  time to a usable chat list, time to open a chat and to scroll its
  history, CPU idle and while messages arrive, RSS (ttuyrmsh alone vs the
  browser's whole process tree for the Teams tab). A script drives both:
  the TUI through a pty, Teams web through a headless Chrome on the
  ttuyrmsh profile (DevTools), sampling `/proc` for every process.
  Done: `bench/bench.py`, results in `bench/README.md` (2026-12-14: 43 MB
  against 1 GB PSS, 0.2% against 8.5% of a core idle, list in 0.09 s
  against 3.5 s).
- **Navigation as in Teams**, in polishing rounds: compare a Teams web
  screen with ours in the Notes chat (headless Chrome capture next to a
  pty snapshot) and close the gaps. Done so far: the pinned bar, block
  spacing, the chat list chips. Next, all agreed on 2026-12-14, in this
  order:
  - [x] draft per chat (today the text follows you to the next chat)
  - [x] "↓ N new" when scrolled up; a click goes to the end
  - [x] day separators (Today, Yesterday, the date)
  - [x] a click on a reply's quote goes to the quoted message (older pages load until it shows)
  - [x] previous / next chat and "go to chat" from anywhere: `Alt+↑↓` (headers skipped), `Ctrl+Alt+G` as Teams web
  - [x] who reacted: right-click a reaction chip (the left button toggles it, as in Teams) or `w` on a selected message; names in the status line. Not on hover: every mouse move would redraw
  - [x] search in this chat: `Ctrl+F` or the header's 🔍 start in the open chat, `Tab` widens to every chat
  - [x] "new messages" line, opening as far down as keeps the line in view, also while pictures and late messages come in (from the read marker when opened; the line stays until another chat opens; unread past the first page: no line)
  - [x] the chat's menu in the list and the header's ⋯: mark read/unread, move
        to section, remove from section, copy link, hide (right-click, `m`,
        Shift+F10; `/` still finds a hidden chat, whose menu shows it again;
        a collapsed section opens for the chat selected in it). Recorded in
        Teams web on Notes: sections are one POST of `AddItem`/`RemoveItem`
        actions with the `folderHierarchyVersion`; hide is the
        `unpinnedTime` and `historyHiddenTime` properties. Left out:
        "New section", reordering inside a section, and hiding the history
        before `historyHiddenTime` as Teams web does
  - [ ] a section's own menu (`m` on its header), as the GUI's: unread only,
        order, rename, remove (`teams::update_folder`, `delete_folder`), and
        moving a chat within it (`teams::reorder_folder`). The
        list already shows a section's order and "unread only"
  - [x] the pinned bar's menu: its ⋯ has Teams' "Show in chat", "Unpin for
        everyone" and "See all"; all pinned is a list (also `Alt+P`) where
        Enter goes to the message and `u` unpins. Teams web shows them in the
        chat's details pane; here a popup
  - [x] unread count in the terminal title: "(3) ttuyrmsh", as Teams web's
        tab; the terminal's own title is saved and put back on quit (xterm's
        push/pop title, which terminals without it ignore)
  - [x] mute a chat: Mute/Unmute in the chat's menu (`alerts` "false", as
        Teams web's setChatConversationMuteStatus sets it), 🔕 in the list,
        no desktop notification but for an @ to you, out of the title's
        count. Not on Notes, which the service won't mute. Tried by the user
        on a real chat (2026-12-15): Teams showed it muted, and unmuted
  - [x] "Seen" on your last message (`consumptionhorizons`): "👁 Seen" when
        everyone else has read it, "Seen by 2 of 4" in a group, under your
        message when it is the chat's last; chats of up to 20, as Teams.
        Read with the chat's details, so on opening and every 30 s, not
        live. Checked by reading real horizons and with fake ones; the line
        on a real chat is left to the user's eye
  - [x] profile card on the author's name: a click on it (groups) or `a` on
        a selected message; name, presence and status message, job,
        department, company, guest, email (fetchShortProfile and presence).
        Enter opens your chat with them, `y` copies the address. Teams' card
        also has phone, office and local time, which this profile lacks
  - [x] "Shared" tab: files and links of the chat, from the cache (the
        header's 📎 or `Alt+O`, over the conversation): newest first, one per
        address, as far back as the history was fetched (up to 500 items
        from 20,000 messages); Enter opens, `d` downloads, `g` goes to the
        message, `y` copies. Teams' tab also lists files the service knows
        beyond the fetched history; this one does not ask it
  - [x] your status and status message: yours on the list's title; a click
        or `s` opens the menu: Available, Busy, Do not disturb, Be right
        back, Appear away, Appear offline, Reset, and the status message
        (set, edit, clear). The requests are Teams web's own (read in its
        code): `forceavailability` and `publishnote` on regionGtms'
        presenceUPS. Left out: durations and "clear after". Tried by the
        user (2026-12-15): the status, then Reset; the status message was
        left alone (it is seen at work)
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
  - Measured (`bench/image_preview`, its own project: synthetic JPEGs,
    ratatui-image 12 with each protocol forced, drawn off screen, RSS
    from /proc). One preview, KB of RSS over the program's 3.5 MB:

    | image | protocol | peak (decode) | kept, 40×15 cells | kept, 80×30 |
    |---|---|---|---|---|
    | phone photo 4032×3024 (3.1 MB) | any | +51 900 | +1 700 to +3 400 | n/m |
    | reduced 800×600 (125 KB) | halfblocks | +5 600 | +1 500 | +2 100 |
    | reduced 800×600 | sixel | +5 700 | +3 400 | +7 700 |
    | reduced 800×600 | kitty | +5 700 | +3 300 | +7 600 |
    | reduced 800×600 | iTerm2 | +5 800 | +2 400 | +4 500 |

    Encoding takes 2–20 ms. The binary grows by 0.9 MB at most (JPEG and
    PNG decoders only; every codec of `image`: +6 MB). The pixels are
    gone once the protocol is made, so the peak is the decode: 36 MB of
    pixels for a phone photo, which alone breaks the 20 MB budget, 1.4
    MB for the reduced one. The kitty protocol in ratatui-image sends the
    pixels itself (shared memory when the terminal offers it); handing
    the terminal a file path is not offered, so that idea would need our
    own escape codes.
  - Decision, from the numbers: worth building only with Teams' reduced
    image (never the original), one decode at a time on a worker, only
    the previews on screen kept (about 2–8 MB for a screenful), and
    halfblocks or iTerm2 before sixel/kitty when the terminal offers
    several. Still off by default. Not built: whether to is in Open
    questions, with tmux, which this machine does not have.
  - Done, `--previews` (the user, 2026-12-15: "the thumbnail could work";
    `tui/preview.rs`). Teams keeps several views of each pasted image:
    `imgo`, which messages link, is already reduced (800×600, 41 KB for a
    3 MB photo); `imgpsh_thumbnail_sx` is 360×270 (12 KB); the original
    is `imgpsh_fullsize` (`imgpsh_fullsize_anim` keeps a GIF moving: what
    a click opens). A preview comes from the thumbnail, else `imgo`,
    never the original; the decode is capped at 8 MB, one at a time on a
    worker; the room under the 📷 box is sized from the message's
    width/height (40 columns and 12 rows at most); only the previews on
    screen plus 6 are kept. The protocol is the one the terminal answers
    (else half blocks), shown in `--stats`. A click opens the image as
    before. Measured in Notes with a phone photo, half blocks: 46.5–47.7
    MB against 45.5–46.6 MB without. Left out: GIFs and images from
    other hosts (the 📷/🎬 box only), forwarded messages' images, and a
    choice of protocol other than the terminal's. Half blocks were found
    too coarse (the user, Guake, 2026-12-15): a terminal that draws no
    images now gets none, and says so; `--previews=halfblocks` forces
    them. Guake, GNOME Terminal and Ptyxis use VTE, which has sixel, but
    none of them turns it on.

### Teams' look, screen by screen (2026-12-16)

Compared with Teams web (light theme, 1500×860, pt-BR) by screenshot and
`getComputedStyle`, and matched: the chat list, the chat's header,
messages, the hover bar and the message's ⋯ menu, the emoji picker, the
composer with its format bar and @mentions, search, a person's profile,
a new chat, a group's people, and settings. At rest the GUI stays at
~238.5 MB PSS (release, offline, as before); start-up is unchanged within
noise (best 0.93 s before, 0.94 s after); idle CPU ~0%. The format bar
and the messages' hover bars are now built when first needed: their
hidden SVG icons cost ~3 MB.

Left as they are, and why:

- Teams' GIFs and stickers in the picker, and its Outlook, translation
  and report items in the message menu: we have none of these.
- A person's organization chart, tabs and work hours on the profile:
  not in what we read (the profile call gives name, job, department,
  company, email and presence).
- A new group's name: Teams names a group from the chat's header after
  it is made; our draft no longer asks for one up front (Rename, in the
  group's people, does it).
- A deleted message's look and the "New messages" line: the Teams chat
  used for the comparison showed neither, so ours are unchanged.
- The idle PSS cap asked for was 235 MB; the calendar pane, added just
  before, keeps it at ~238.5 MB (see the calendar entry above).
- GUI memory, 2026-12-17, the real account on an offscreen display (PSS,
  same build profile): 213 → 178 MB at rest, 236 → 195 MB while messages
  arrive. What held it, found by taking the page apart:
  - date formatters: each `toLocaleString` made its own, 222 000 ICU strings
    at the start (`dateText`, one per shape);
  - the chat list: a row in full is ~124 KB, and 300 were drawn for the ~20
    seen (`fillRows`: the others stay empty at their height);
  - Mesa's driver with LLVM in our own process, loaded by WebKit's question
    about the GPU (`no_gpu_driver_here`), and a malloc arena per thread
    (`few_arenas`).
  CPU: GTK's overlay scrollbars fade out, and without the GPU each step
  painted the whole window: 3.2 s of CPU in the 5 s after a chat opens,
  0.25 s with our own (`.gtk ::-webkit-scrollbar`).
  Scrolling a long chat up (840 messages, offline): 52-56% -> 36% of a
  core, 249 -> 211 MB. Over 4 040 messages in a minute the memory stays at
  207-216 MB: no growth. JSC's JIT on: the same CPU, +20 MB, so still off.
  Tried, no gain: WebKit's cache model (the smallest one costs more), media
  and WebGL off, other font lists, unusual characters in titles.

## Housekeeping

- `cargo test --release -p ttuyrmsh-tui -- --ignored renders_the_cache`
  renders every cached message at widths 30/60/120 and fails on any line
  wider than the pane, showing only its shape (letters masked). Run it
  after touching `bubbles.rs`.
- `cargo test --release -p ttuyrmsh-tui -- --ignored markdown_round_trip
  --nocapture` sends every cached message HTML -> Markdown -> HTML and
  fails if the text changes (45k messages: 11 lose formatting, none text).
  Run it after touching `tomd.rs` or `from_markdown`.
- `cargo test --release -p ttuyrmsh-core -- --ignored draft_round_trip
  --nocapture` reads every cached message into the rich text draft and
  back, and fails past 0.1% changed (`SHOW_HTML=1`: their masked shapes).
  Run it after touching `draft.rs`.
- ~~Split `tui.rs` (one large `impl App`) into chat list, conversation
  and message box~~ done: `tui.rs` keeps the state, the loop, keys,
  mouse, the frame and the status line (5578 → 2294 lines); the methods
  went by area to `chatlist.rs`, `conversation.rs`, `msgbox.rs` (sending,
  drafts, "typing…", mentions), `people.rs` (the people panel, new
  chats), `search.rs` and `saved.rs`, beside the panels that already had
  their own file. Moved as they were, made `pub(super)`.
- ~~Release profile in `Cargo.toml`~~ done: `lto`, `codegen-units = 1`,
  `strip` (8.9 → 5.2 MB). `panic = "abort"` left out: a panic in a
  spawned task would take the whole TUI down.
- ~~README "Scope" still lists reactions as out~~ done.
- ~~`Cargo.toml` `repository` placeholder~~ done: `authors` and
  `repository` set in the workspace.
- ~~One core crate for everything~~ done (2026-12-16): the Teams client
  is its own crate, `ttuyrmsh-teams`, writing through a `Store` trait;
  `ttuyrmsh-core` keeps the cache, drafts and the rest, and re-exports it.
  The API it speaks is in `docs/api/openapi.yaml`.

## Out for now

- Activity in the TUI (the GUI has it since 2026-12-17). And telling Teams
  what was read in it: probably `isread` on the entry
  (`…/48:notifications/messages/{id}/properties?name=isread`) and the
  stream's `consumptionhorizon`, neither tried yet; until then what is
  read in our panel is kept on this computer.
- Channels and teams (if ever, read-only first).
- Calls inside the app (audio/video media, Teams call signaling): the
  biggest possible project and the heaviest in RAM. Calls are noticed
  (step 6) and answered in the browser instead.
- Multiple accounts at once.
