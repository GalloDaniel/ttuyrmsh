# ttuyrmsh

A minimal, unofficial Microsoft Teams chat client for the terminal, in Rust.
One 10 MB binary instead of a browser.

The name is the bricks it stands on, mashed together: **tty** + **tui** +
**rm** + **sh**. Say it "tuírmiche", roughly *too-EER-mee-shee*.

<p align="center">
  <img src="docs/img/startup.svg" alt="Start-up race in real time: ttuyrmsh shows its chat list after 0.09 s, Teams web after 3.5 s">
</p>

## Why

Teams is a chat app that costs as much as a browser, because it is one: a
gigabyte of memory and a steady slice of CPU, all day, to show text
messages. On a developer's machine that memory belongs to builds, AI agents
and test suites.

ttuyrmsh does the part of Teams a developer uses all day (1:1, group and
meeting chats, live, with notifications, formatting, files, reactions and
replies) and gives the rest of the machine back. Every feature is weighed
against one rule: **use as little RAM as possible**. Data lives on disk;
memory holds what is on screen.

Calls, channels and the rest of Teams stay in Teams: a meeting's Join
button opens it in the browser.

### Benchmarks

Same machine, same chat, same scenario, measured by [`bench/bench.py`](bench/):

<p align="center">
  <img src="docs/img/bench.svg" alt="ttuyrmsh against Teams web: start-up 0.09 s against 3.5 s, memory 43 MB against 1027 MB, CPU at rest 0.2% against 8.5%, CPU while messages arrive 0.2% against 19.8%">
</p>

|                                | ttuyrmsh    | Teams web           |
|--------------------------------|-------------|---------------------|
| start-up to a usable chat list | 0.09 s      | 3.5 s               |
| memory (PSS, whole process tree) | 43 MB     | 1027 MB (peak 1478) |
| CPU at rest (% of one core)    | 0.2%        | 8.5%                |
| CPU while messages arrive      | 0.2%        | 19.8%               |
| new message on screen after    | 0.42–0.49 s | 0.54–0.72 s         |
| processes                      | 2           | 14                  |

Intel Core 7 150U, Linux, 2026-12-14. Teams web ran in headless Chrome, so
a real window (or the desktop app, also Chromium) costs more: its numbers
are a floor. Method and caveats in [`bench/README.md`](bench/README.md).

## How it works

ttuyrmsh speaks to the same internal APIs as Teams web; it does not wrap a
browser.

- **Login.** `ttuyrmsh login` opens Chrome/Chromium (or
  `$TTUYRMSH_BROWSER`) with its own profile and reads the Azure AD redirect
  through DevTools on 127.0.0.1. The token is exchanged for a skypetoken at
  `authsvc`, as the Teams client does. The session, refresh token included,
  is kept in `~/.config/ttuyrmsh/session.json` with mode 0600.
- **Chat service.** Chats, messages, sending, edits and reactions go to
  `{region}.ng.msg.teams.microsoft.com`; people, presence and files to
  Microsoft Graph and Teams' own endpoints (files you send go to your
  OneDrive, shared with your organization, as Teams does).
- **Live updates.** Teams pushes events (new messages, edits, reads,
  typing) over its Trouter WebSocket; each push triggers an incremental
  sync from a cursor, which also catches edits and reactions on old
  messages. Polling is the fallback when the socket is down.
- **Disk first.** Conversations and messages are cached in SQLite
  (`~/.local/share/ttuyrmsh/cache.db`, mode 0600) as the raw JSON the
  service sent, deflate-compressed. Start-up draws from the cache and then
  refreshes; scrolling reads the disk before the network; memory keeps only
  typed fields of what is on screen.
- **Terminal UI.** [ratatui](https://ratatui.rs) draws Teams' layout as
  bubbles, with mouse support, a formatted-text composer and Teams' HTML
  rendered as far as a terminal goes.

The code is two crates: `crates/ttuyrmsh-core`, the UI-agnostic library
(auth, chat service, push, sync, cache), and `crates/ttuyrmsh`, the CLI and
terminal UI.

> These APIs are undocumented and can change at any time. Using them may go
> against your organization's policies or Microsoft's terms: that is your
> call.

Standing on the shoulders of
[purple-teams](https://github.com/EionRobb/purple-teams),
[squads-app](https://github.com/kernoeb/squads-app) and
[teams-for-linux](https://github.com/IsmaelMartinez/teams-for-linux).
No code from them is copied here.

## Getting started

You need Rust (stable) and Chrome or Chromium for the login.

```sh
cargo build --release
./target/release/ttuyrmsh login   # a Chrome window; it closes itself after you sign in
./target/release/ttuyrmsh         # the terminal UI
```

`ttuyrmsh --help` lists the rest: sending from the command line, search,
`watch`, `logout`.

For development, the `fast` profile builds in seconds (optimized, no LTO):
`cargo build --profile fast`, `cargo test --profile fast`. The roadmap is
in [`docs/ROADMAP.md`](docs/ROADMAP.md).

## License

MIT
