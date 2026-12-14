# ttuyrmsh

A minimal, unofficial Microsoft Teams chat client for developers, in the
terminal. One small binary instead of a 2 GB Electron app.

The name is the bricks it stands on, mashed together: **tty** + **tui** +
**rm** + **sh**. Say it "tuírmiche", roughly *too-EER-mee-shee*.

**Status:** early but usable. Terminal UI with chat list, conversation view,
sending, unread markers, desktop notifications and live updates (pushed by Teams, polling as a fallback).

## Scope

In: 1:1 chats, group chats, meeting chats, real-time updates, unread counts,
desktop notifications, opening meetings in the browser, reactions, replies,
forwarding, saved messages, presence, received files and bot cards,
editing and deleting your messages, sending images and files (other
files go to your OneDrive with a link people in your organization can
open and edit, as Teams does).

Out (on purpose, for now): channels/teams, calls inside the app. See `docs/ROADMAP.md` for what comes next.

## Build

```sh
cargo build --release
./target/release/ttuyrmsh --help
```

Working on it, the `fast` profile builds in seconds instead of minutes
(optimized, but no LTO): `cargo build --profile fast` (binary in
`target/fast/`), `cargo test --profile fast`. The `preview` test draws a
sample chat as text and compares it to `crates/ttuyrmsh/tests/preview.txt`:
a visual change shows as a diff (`TTUYRMSH_PREVIEW=write` takes it).
Before a commit, `cargo test --profile fast -p ttuyrmsh -- --ignored
renders_the_cache` draws every chat on this computer at three widths.
On Linux, linking with mold (`-C link-arg=-fuse-ld=mold` in
`~/.cargo/config.toml`) saves more.

## Usage

```sh
ttuyrmsh login          # opens a Chrome window; closes itself after login
ttuyrmsh                # terminal UI (add --no-notify to silence notifications)
ttuyrmsh chats          # numbered list of recent chats
ttuyrmsh read 3         # latest messages of chat #3
ttuyrmsh send 3 hello   # send a message
ttuyrmsh send me hello  # "me" is your Notes chat (chat with yourself)
ttuyrmsh send 3 -f shot.png look  # with an image (PNG, JPEG, GIF, WebP)
ttuyrmsh send 3 -f build.log      # a file: OneDrive, shared with your organization
ttuyrmsh search relatorio q3      # messages in the local cache, newest first
ttuyrmsh watch --notify # follow new messages live, with desktop notifications
ttuyrmsh logout
```

### Terminal UI keys

| Where       | Keys |
|-------------|------|
| chat list   | `↑↓`/`jk` move · `Enter` open · `/` filter · `f` the chips on top, as Teams': Unread, Chats (1:1 and group), Meetings (a click on one turns it on or off) · `n` new chat (search people in the organization; one person opens your 1:1, more make a group, created with its first message) · `o` join meeting / open in Teams web · `r` reload · `z` compact bubbles · `q` quit |
| message box | as in Teams: what you were writing stays with its chat when you go to another (✎ by it in the list) · one line until you format, then a toolbar on top · one line: `Enter` send, `Alt+Enter` new line; formatting open: `Enter` new line, `Alt+Enter` (or `Ctrl+Enter`) send · buttons at the right: `Alt+X` format (opens the toolbar), `Alt+E` emoji, `Alt+A` attach (choose files, or paste an image), ➤ send · `↑` (empty box) select messages · `Esc` closes a menu, else back to the list · `Ctrl+O` join meeting / open in Teams web · `Ctrl`/`Alt`+`←→` move by word · `Ctrl`/`Alt`+`Backspace`/`Delete` delete a word · `Shift`+arrows (`Ctrl`+`Shift` by word) or a mouse drag select · `Ctrl+A` select all · `Ctrl+C`/`Ctrl+X` copy/cut · `Ctrl+Z`/`Ctrl+Y` undo/redo · `Ctrl+B` bold · `Alt+I` italic · `Alt+U` underline · `Alt+S` strike · `Ctrl+E` code · `Alt+C` font color · `Alt+H` highlight · `Alt+L`/`Alt+N`/`Alt+Q` list / numbered / quote · `Tab`/`Shift+Tab` indent (in a table: next / previous cell) · `Alt+K` link · `Alt+T` table · `Alt+M` more (paragraph styles, code block, clear formatting, rule, table rows and columns, undo) · `@` + a name: mention someone (this chat's people first, then everyone known, then a search of the whole organization; `Tab`/`↑↓` pick, `Enter` insert; someone outside the chat, marked 🪪, goes as their contact card, as Teams does) · `Alt+V` attach the clipboard's image · drop files on the terminal to attach them (images show in the message; other files go to OneDrive, shared with your organization) · `Backspace` (empty box) removes the last attachment |
| group and meeting chat people | `Ctrl+G` or the header's `👥 N people ▾` (`👥 N ▾` in a meeting chat): the people panel, as in Teams (presence of each, ✎ rename, + add people with search, `Enter` on someone opens your chat with them, `Delete`/`x` twice removes them, ↩ leave with `Enter` twice) |
| group chat commands | the same in the message box: `/rename Name` (empty: back to the members' names) · `/add @Ana` · `/remove @Ana` (pick with `@`) · `/members` · `/leave` (`Enter` twice) |
| selected message | a bar under it, as in Teams: 👍 ❤️ 😆 😮, ☺+ (every emoji), ❝ reply (✎ edit on yours) and ⋯ more · `↑↓` move · `Enter`/`r` reply · `e` edit (yours) · `m` (or ⋯) the menu: forward, copy link, copy text, save, remind me (Teams reminds you: in 20 min, 1 h, 3 h, tomorrow or next Monday at 9:00; once set, open or done, remove reminder), delete, pin / unpin for everyone (pinned messages show a 📌, and the latest sits in a bar under the chat's header, as in Teams: a click goes to it, `1/3 ›` shows the next; saved ones a 🔖 and those with a reminder a ⏰, by their time), mark as unread (until you open the chat again), history; in it, each item's letter picks it · `f` forward (then pick the chat) · `F` forward several: `Space` picks messages (☑, as many as you like: they go 5 to a message, as Teams sends them), `Enter` goes on to the chat · `c` copy Teams' link to the message · `y` copy text · `s` save / un-save · `p` pin / unpin · `u` mark as unread · `d` (or `Delete`) delete (yours; twice) · `h` history of an edited or deleted message (opens under it) · `+` react: every emoji, type to search, `Enter` reacts · `1`–`6` quick 👍 ❤️ 😆 😮 😢 😠 · `Esc` back |
| anywhere    | `Ctrl+F` search messages (every chat on this computer; words as you type, accents ignored; `Enter` opens the chat at the message; `Ctrl+F` again brings the results back) · `PgUp`/`PgDn` scroll the conversation · `F2` mouse on/off · `Ctrl+C` quit |

### Mouse

Click a chat to open it, a link to open it, a mention or contact card to open your chat with
that person, a message to select it, and the actions under the
selected message (reactions, reply or edit, ⋯ more) or a reaction chip to
toggle it. The wheel scrolls the list and the conversation. Dragging in the
conversation selects text there only (not the chat list beside it) and
copies it on release, without the bubbles' padding (needs `wl-copy`,
`xclip` or `xsel`).

`F2` (or `--no-mouse`) hands the mouse back to the terminal, for its own
selection. Most terminals also do that while `Shift` is held.

### Formatting

The message box edits formatted text, as Teams' does: select text and
press a toolbar button or its key, and it shows formatted as you write
(bold, italic, underline, strike, code, font color and highlight from
Teams' palettes, lists, quotes, code blocks, headings, tables, rules,
links, mentions). Teams' typing shortcuts work too and leave no marks
behind: `**bold**`, `*italic*`, `~~strike~~`, `` `code` ``, `- ` or `1. `
at a line start for a list, `> ` quote, `#` heading, ```` ``` ```` then
`Enter` for a code block, `---` then `Enter` for a rule. Editing a sent
message brings its formatting back into the box.

On the command line (`send`, `edit`), text is GitHub Flavored Markdown,
the way Teams renders it: `**bold**`, `*italic*` or `_italic_`,
`~~strike~~`, `` `code` ``, fenced ```` ``` ```` code blocks (with a
language: ` ```rust `), `> quote`, `- list` and `1. list` (nested too),
`- [ ] task` (sent as ☐ / ☑), `# headings`, tables (`| a | b |`), `---`
rule, `[text](https://…)` and bare links. A single line break is kept,
as in any chat box.

Received messages keep their formatting too, as far as a terminal goes:
bold, italic, underline, strikethrough, font colors and highlights,
inline code and code blocks, quotes, lists (nested ones indented), rules, tables (cells split by `│`),
mentions and links. Images show as a 📷 box: clicking it downloads the
image to a private temporary folder (`$XDG_RUNTIME_DIR/ttuyrmsh/images`,
emptied at logout) and opens it in your image viewer. Your Teams token is
only sent to Teams' own media servers, never to other image hosts.
Click a link to open it: Teams links in the ttuyrmsh
browser window, which is signed in to Teams; any other link in your
default browser. A file shows as a 📎 card: a click opens it in that
window, the ⤓ beside it downloads it to your Downloads folder (through
Microsoft Graph, as sending files does; `name (2)` when the name is
taken). Forwarded messages show as Teams shows them: a box with
"↪ Name" on top, under the comment sent with them. When someone types,
their name and a bubble of bouncing dots show at the end of the chat.

The chat list follows your Teams sections (VIPs and your own folders, in
your order, collapsed or not; `Enter` or a click on a section folds it),
with everything else under "Chats". At the top, **🔖 Saved** lists the
messages you saved: `Enter` opens the chat at that message. Under it,
**⏰ Reminders** is Teams' Reminders panel (the count: those still open):
the messages Teams will remind you of, the soonest first, with chips to
filter as Teams does (Overdue, Upcoming, Done; `f` or a click); `Enter`
opens the message, `x` marks it done, `1`–`5` moves it (20 min, 1 h, 3 h,
tomorrow or next week at 9:00), `d` removes it; each card has ✓ (mark done) and ⋯ (a menu with all of that; `m` opens it). The `@` of a
1:1 chat takes the person's presence color: green available, red busy,
yellow away, pink out of office, gray offline (asked only for the chats on
screen, when they scroll in and then every minute). In a chat,
`s` (or the save button) saves the selected message or un-saves it.

Above each conversation, a header says who or what it is: for a 1:1 chat
the person's presence (Available, Busy, In a meeting…), status message,
job title and email; for a group its members; for a meeting its time,
organizer, a people button (the same panel as in groups) and a Join
button. When a reply quote names its author "Display Name" (some Teams
clients send that), the name comes from the author's account.

Scrolling up past the oldest message loads the history before it, all the
way to the start of the conversation.

Conversations are drawn as bubbles: yours on the right, others on the left,
one color per person in group chats (made for dark terminal themes).

Opening a chat marks it as read in Teams too (others see the read receipt).

## How it works

ttuyrmsh talks to the same internal APIs as the Teams web app: an Azure AD login
as the Teams client, exchanged for a skypetoken at `authsvc`, then the chat
service (`{region}.ng.msg.teams.microsoft.com/v1/users/ME/conversations`).
These APIs are undocumented and can change at any time. Using them may go
against your organization's policies or Microsoft's terms, so that is your call.

`ttuyrmsh login` starts Chrome/Chromium (or `$TTUYRMSH_BROWSER`) with its own
profile in `~/.cache/ttuyrmsh/browser-profile` and DevTools on 127.0.0.1, and
reads the OAuth redirect from there: AAD's redirect page now bounces away
after 3 seconds, so copy-pasting it is unreliable (`--manual` still exists).

The session (including the refresh token) is stored at
`~/.config/ttuyrmsh/session.json` with mode 0600. Treat it like a password.

Standing on the shoulders of
[purple-teams](https://github.com/EionRobb/purple-teams),
[squads-app](https://github.com/kernoeb/squads-app) and
[teams-for-linux](https://github.com/IsmaelMartinez/teams-for-linux).
No code from them is copied here.

## Layout

- `crates/ttuyrmsh-core`: UI-agnostic library (auth, chat service, models)
- `crates/ttuyrmsh`: the CLI (and later the TUI)

## License

MIT
