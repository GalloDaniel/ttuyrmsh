<h1 align="center">ttuyrmsh</h1>

<p align="center">
  <b>Microsoft Teams chat, without Microsoft Teams.</b><br>
  A terminal app, a light desktop app and an MCP server for your agents,<br>
  all in Rust, all speaking Teams' own protocol. No Electron. No browser tab. No fan noise.
</p>

<p align="center">
  <img src="docs/img/tui.png" alt="ttuyrmsh in a terminal: the chat list, a group chat about a release with code, reactions and a quoted reply, and today's agenda with the meeting on now" width="100%">
</p>

<p align="center">
  <a href="#get-it-running">Get it running</a> ·
  <a href="docs/FEATURES.md">What it does</a> ·
  <a href="#numbers">Numbers</a> ·
  <a href="docs/api/openapi.yaml">The Teams API, written down</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

---

Teams is a chat app that costs as much as a browser, because it is one: a
gigabyte of RAM and a steady slice of CPU, all day, to show you text. Your
laptop fan has opinions about it. So does your build.

**ttuyrmsh** does the part of Teams you live in (chats, groups, meetings'
chats, files, reactions, reminders, the agenda) and gives the rest of
your machine back:

|  | memory | start-up | CPU at rest |
|---|---:|---:|---:|
| **Teams web** | 1,016 MB | 7.5 s | 16% |
| **ttuyrmsh GUI** | 223 MB | 1.1 s | 0.07% |
| **ttuyrmsh TUI** | 33 MB | 0.03 s | 0.15% |
| **ttuyrmsh MCP** | 8 MB | 0.003 s | 0% |

The name is the bricks it stands on, mashed together: **tty** + **tui** +
**rm** + **sh**. Say it "tuírmiche", roughly *too-EER-mee-shee*. Nobody
gets it right the first time; that's part of the charm.

## Three ways in

### 🖥️ The terminal app

`ttuyrmsh`. Teams' layout as bubbles in your terminal: sections, unread,
mentions, rich text both ways (bold, lists, code, tables, colors), Teams'
own emoji, reactions, replies, forwards, pins, saved messages, reminders,
scheduled send, files, image previews (kitty, WezTerm, foot, Ghostty…),
search that works offline, the agenda with a Join button, desktop
notifications. Mouse or keyboard. Works over SSH.

### 🪟 The desktop app

`ttuyrmsh-gui`. For the days you don't want a terminal, or for the
colleague who never will: a window that looks like Teams (light and dark,
English, Português, Español), built on the system webview instead of a
bundled Chromium. Same features, same core, a fifth of Teams' memory.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/gui-dark.png">
  <img src="docs/img/gui.png" alt="The desktop app: Teams' chat layout, a Claude summary inside the chat, a scheduled message, the composer and the agenda; made-up chats" width="100%">
</picture>

### 🤖 The MCP server

`ttuyrmsh mcp`. Teams as tools for Claude Code or any MCP client:
list and read chats, search (offline or Teams' own), send, react, summarize
a chat, propose a draft you approve, download attachments, read the
agenda.

```sh
claude mcp add ttuyrmsh -- ttuyrmsh mcp
```

It starts in milliseconds, idles at 8 MB, and hands the model the text as
Markdown instead of Teams' HTML and metadata: 30 messages of a group chat
cost **~2,900 tokens instead of ~11,200** as Teams' API sends them (3.8×
less context).

### …and Claude, inside the chat

In both apps, select a few messages and ask Claude about them: a "frame"
around those messages becomes a private Claude Code session, in your
repository if you want, with your tools and MCP servers. Only you see it.
When it proposes a reply, it lands in your composer, and nothing is sent
until you send it. Summaries of a chat (80 messages, 24 hours, a week) and
rewrites of what you typed are one key away.

## Get it running

You need Rust (stable), and Chrome or Chromium for the login only, unless
you log in with a code (`login --device`, no browser on the machine).

```sh
git clone https://github.com/rafaelsolli/ttuyrmsh && cd ttuyrmsh
cargo build --release
./target/release/ttuyrmsh login   # a browser window; sign in as usual, it closes itself
# over SSH, or with no browser here: a code to type on your phone
# ./target/release/ttuyrmsh login --device
./target/release/ttuyrmsh         # the terminal app
```

The desktop app needs WebKitGTK (Linux):

```sh
sudo apt install libwebkit2gtk-4.1-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev
cargo build --release -p ttuyrmsh-gui
./target/release/ttuyrmsh-gui
```

And from scripts:

```sh
ttuyrmsh chats                       # your chats, most recent first
ttuyrmsh read 3                      # the latest messages of the 3rd
ttuyrmsh send me "remember the milk" # to your own Notes
ttuyrmsh send 3 --at "tomorrow 9h" "good morning!"   # Teams' scheduled send
ttuyrmsh search --server "deploy friday"
ttuyrmsh people ana@contoso.com      # who an address is (or search by name)
ttuyrmsh watch                       # new messages, live
```

`ttuyrmsh --help` has the rest.

## Numbers

Same machine, same chat, same scenario; measured by the scripts in
[`bench/`](bench/), which print numbers only.

<p align="center">
  <img src="docs/img/startup.svg" alt="Start-up race in real time: the TUI shows its chat list after 0.03 s, the GUI after 1.1 s, Teams web after 7.5 s" width="100%">
</p>

<p align="center">
  <img src="docs/img/bench.svg" alt="Memory, start-up and CPU of the TUI, the GUI, the MCP server and Teams web" width="100%">
</p>

|                                   | TUI | GUI | MCP | Teams web |
|-----------------------------------|----:|----:|----:|----------:|
| start-up to a usable chat list    | 0.03 s | 1.1 s | ready in 0.003 s | 7.5 s |
| memory at rest (PSS)              | 33 MB | 223 MB | 8 MB | 1,016 MB (peak 1,513) |
| CPU at rest (% of one core)       | 0.15% | 0.07% | 0% | 16% |
| CPU while messages arrive         | 0.2% | 8.4% | – | 26% |
| new message on screen after       | 0.35–0.48 s | 1.5–2.2 s¹ | – | 0.50–0.71 s |

Intel Core 7 150U laptop, Linux, 2026-12-16, a busy machine (load average
6–8); best of 3 start-ups, 60 s at rest, 5 incoming messages. ¹ the GUI's
time includes sending the message. Teams web ran in headless Chrome, so a real window (or the
desktop app, Chromium too) costs more: its numbers are a floor. Method,
caveats and history in [`bench/README.md`](bench/README.md).

## How it works

ttuyrmsh doesn't wrap a browser: it speaks the same internal APIs Teams web
speaks, and keeps everything on disk.

- **Login**: a real browser signs you in (MFA, conditional access, SSO
  all work), with Teams' own client id; ttuyrmsh reads the redirect
  through DevTools and exchanges the token for Teams' skypetoken. Or,
  with no browser at hand, the device-code flow: a page on any device
  and a code (a tenant may forbid it by policy).
- **Live**: Teams' push socket (Trouter) says *something changed*; an
  incremental sync from a cursor fetches exactly that, edits and reactions
  on old messages included.
- **Disk first**: messages are kept as the raw JSON Teams sent,
  compressed, in SQLite. Start-up draws from disk, scrolling reads disk
  before network, memory holds only what's on screen.

The crates: `ttuyrmsh-teams` (the Teams client), `ttuyrmsh-core` (cache,
drafts, Claude helpers), `ttuyrmsh-tui`, `ttuyrmsh-mcp`, `ttuyrmsh-cli` (the `ttuyrmsh`
binary, which runs the other two) and `ttuyrmsh-gui`.
More in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

### The API, written down

Microsoft doesn't document what Teams' own client talks to. We had to
learn it anyway, so here it is:
[**`docs/api/openapi.yaml`**](docs/api/openapi.yaml), an OpenAPI 3.1 file
covering login, the chat service, saved messages and reminders, scheduled
send, sections, presence, images, the push socket and search, each
operation pointing at the Rust that calls it. Open it in
[Swagger Editor](https://editor.swagger.io) or any OpenAPI viewer.

## Questions you may have

**Is this allowed?** It's your account, used through the same endpoints
Teams uses, at the pace Teams uses them. Whether your organization's
policies are fine with a third-party client is between you and them. This
project is not affiliated with or endorsed by Microsoft.

**Is my data safe?** Tokens and the cache stay on your machine, in files
only you can read (mode 0600). Nothing goes anywhere but Microsoft's own
servers, except what you explicitly ask Claude about.

**Will it break?** Undocumented APIs change. When Teams changes, ttuyrmsh
needs a fix; the code is organized so that's one place.

**Calls? Channels?** Calls and meetings open in your browser with one key
(they're the heaviest part of Teams, and a browser does them well).
Channels and the activity feed aren't here yet. See
[what it does](docs/FEATURES.md).

**Windows? macOS?** Built and used on Linux. Windows builds and opens its
window in CI, which keeps the programs to try (the latest
[Windows run](https://github.com/rafaelsolli/ttuyrmsh/actions/workflows/windows.yml),
Artifacts): new, hardly used yet, no installer. Run `ttuyrmsh.exe login`
once, then `ttuyrmsh-gui.exe`. macOS is untested.

## Contributing

Yes please. [CONTRIBUTING.md](CONTRIBUTING.md) has the build, the rules
(memory first; behave like Teams; never real data in the repo) and where
things go. The plan and its reasons live in
[docs/ROADMAP.md](docs/ROADMAP.md).

Standing on the shoulders of
[purple-teams](https://github.com/EionRobb/purple-teams),
[squads-app](https://github.com/kernoeb/squads-app) and
[teams-for-linux](https://github.com/IsmaelMartinez/teams-for-linux).
No code from them is copied here.

## License

[MIT](LICENSE). Teams' emoticon catalog
(`crates/ttuyrmsh-teams/assets/*.tsv`) comes from
[rusty-teams](https://github.com/danieldaeschle/rusty-teams), MIT, with its
[license](crates/ttuyrmsh-teams/assets/LICENSE-rusty-teams). Microsoft and Teams are trademarks of Microsoft
Corporation; this project only talks to them.
