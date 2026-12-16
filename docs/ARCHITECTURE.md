# Architecture

```
              ┌────────────────────────── your machine ───────────────────────────┐
  terminal ──▶│  ttuyrmsh (ttuyrmsh-cli: commands)               ttuyrmsh-gui     │◀── window
  agents   ──▶│    ├─ no command ─▶ ttuyrmsh-tui (ratatui)       (Tauri, WebKit)  │
              │    └─ mcp ────────▶ ttuyrmsh-mcp (stdio)               │          │
              │                          │                             │          │
              │                          ▼                             ▼          │
              │                      ttuyrmsh-core                                │
              │     cache (SQLite, raw JSON) · drafts · backfill · Claude         │
              │                          │                                        │
              │                          ▼                                        │
              │                      ttuyrmsh-teams                               │
              │     login · chat service · push · presence · search · Graph       │
              └──────────────────────────┬────────────────────────────────────────┘
                                         ▼
          teams.microsoft.com · {region}.ng.msg.teams.microsoft.com · trouter
          presence · asyncgw (images) · substrate (search) · graph (calendar, files)
```

## The crates

| crate | what | depends on |
|---|---|---|
| [`ttuyrmsh-teams`](../crates/ttuyrmsh-teams) | The unofficial Teams client: login, the chat service, the push socket, presence, sections, search, images, files, calendar; Teams' HTML both ways. Keeps nothing: what the service sends goes to a `Store`. | reqwest, tokio-tungstenite |
| [`ttuyrmsh-core`](../crates/ttuyrmsh-core) | What both apps share on top: the SQLite cache (a `Store`), the rich-text draft, history backfill, the Shared tab, due dates, notifications, the Claude helpers (summaries, rewrites, frames). Re-exports `ttuyrmsh-teams`. | rusqlite, flate2 |
| [`ttuyrmsh-tui`](../crates/ttuyrmsh-tui) | The terminal app (a library: `run`). | ratatui |
| [`ttuyrmsh-mcp`](../crates/ttuyrmsh-mcp) | The MCP server for agents, over stdio (a library: `run`). | – |
| [`ttuyrmsh-cli`](../crates/ttuyrmsh-cli) | The `ttuyrmsh` binary: login, commands for scripts (`send`, `read`, `search`, …), `mcp` runs the MCP server, no command the terminal app. One binary, so the GUI and agents find one program. | clap |
| [`ttuyrmsh-gui`](../crates/ttuyrmsh-gui) | The desktop app: a Teams-like window, plain HTML/CSS/JS in `ui/`, Rust commands in `src/`. Built only on request (needs WebKitGTK). | tauri |

A feature lands in the lowest crate that can hold it: the request in
`ttuyrmsh-teams`, what both apps need in `ttuyrmsh-core`, and each front-end
only draws. When one front-end had something the other now needs, it
moves down.

The API the client speaks is written down in
[`docs/api/openapi.yaml`](api/openapi.yaml).

## How a message gets on screen

1. **Start.** The chat list and the open chat are drawn from the cache
   (`cache.db`) before any request: 0.09 s to a usable list.
2. **Catch up.** `sync` asks the chat service for conversations active
   since the saved cursor, then for each one's messages *changed* since
   then (the service filters by `version`, so edits, deletions and
   reactions on old messages come back too). Everything lands raw in the
   cache; the cursor moves.
3. **Live.** `trouter` keeps Teams' push socket open. A push says only
   "something happened here": it triggers step 2 for that chat, which is
   cheap. Typing comes straight from the push. If the socket dies, polling
   takes over until it is back.
4. **Scroll.** Older messages come from the disk first; the service is
   asked only below what the cache holds without holes (a `Chain`: the
   floor down to which the cache is complete, and the service's link to the
   page before).

## Memory rules

- **Disk is the truth, RAM a window.** Raw JSON on disk
  (deflate-compressed with a preset dictionary of Teams' boilerplate); memory holds typed fields of what is on
  screen plus a margin. The GUI keeps at most 300 messages in the page.
- **Images**: Teams' reduced views, fetched for what is on screen, drawn,
  dropped.
- **No browser where a file will do.** A browser is used for the login
  only (it does MFA and conditional access better than any of us), and
  meetings open in it.

## Where things are

| | |
|---|---|
| session (tokens) | `~/.config/ttuyrmsh/session.json`, mode 0600 |
| cache | `~/.local/share/ttuyrmsh/cache.db`, mode 0600 |
| login browser profile | `~/.cache/ttuyrmsh/browser-profile` |
| drafts, nicknames, tags, due dates | in the cache |

## The GUI

`crates/ttuyrmsh-gui/ui` is the page: no framework, no bundler, ~5.5k lines
of plain JS. Message HTML is sanitized in Rust (ammonia) before it reaches
the page; images go through a `media://` scheme so the token stays in
Rust. Strings are English in the code and translated by `i18n-pt.js` and
`i18n-es.js`. `bench/shot.py` renders the page in a headless Chrome with a
mocked backend and made-up chats, for screenshots and checks without a
window.
