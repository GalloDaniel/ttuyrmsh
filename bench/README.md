# Benchmarks

Teams web against ttuyrmsh's three faces, on the same machine, with the
same account, in your Notes chat. Every script prints numbers only: no
message text, names or ids.

| script | measures |
|---|---|
| `bench.py` | the TUI and Teams web (headless Chrome), same scenario |
| `gui.py` | the desktop app, on an offscreen display |
| `mcp.py` | the MCP server: each tool's latency, its memory, tokens per answer |
| `shot.py`, `tuishot.py` | screenshots of the GUI and the TUI with made-up chats |

`results.json` holds the latest numbers; `python3 -I docs/img/make_charts.py`
draws the README's charts from it.

## Latest results

2026-12-16, Intel Core 7 150U (12 threads), 30 GB, Linux 7.0, release
builds, Chrome stable headless. The machine was busy (load average 6–8),
which shows most in start-ups; 3 start-ups, 60 s at rest (30 s for the GUI
and the MCP server), 5 incoming messages.

|                                   | TUI | GUI | MCP | Teams web |
|-----------------------------------|----:|----:|----:|----------:|
| start-up to a usable chat list    | 0.03 s | 1.10 s | ready in 0.003 s | 7.49 s |
| open Notes                        | 0.08 s | 1.17 s¹ | – | 0.81 s |
| memory at rest (PSS)              | 33 MB | 223 MB | 8 MB | 1016 MB (peak 1513) |
| CPU at rest (% of one core)       | 0.15% | 0.07% | 0.00% | 16.2% |
| CPU while messages arrive         | 0.19% | 8.4% | – | 26.1% |
| new message on screen after       | 0.35–0.48 s | 1.48–2.17 s² | – | 0.50–0.71 s |
| CPU scrolling up 15 pages         | 0.7% | 29%³ | – | 11.4% |

¹ start to an open chat. ² send included. ³ a long chat (354 messages
read, 300 kept in the page), one page per 0.5 s; Notes' history is short
for the others.

A second GUI run: 1.32 s, 208 MB, messages after 0.74–1.20 s. Teams web's
first run of the day, on a profile unused for two days, was heavier still
(6.6 s, 1104 MB, 63% CPU at rest while it caught up): the table has its
second, warm run.

What changed since 2026-12-14 (below): the TUI is lighter (43 → 33 MB),
the bench now runs it without the history backfill (a one-off download in
the background that it was measuring by accident), and a bug that held the
push socket for two minutes on networks with a broken IPv6 route (polling
meanwhile, so messages showed after ~5 s) is fixed.

## The MCP server

`mcp.py` starts `ttuyrmsh mcp` as an agent would (stdio, JSON-RPC) and
calls only read-only tools: nothing is sent, nothing is marked read.

| tool | median | answer |
|---|---:|---:|
| `whoami` | 0 ms | ≈24 tokens |
| `read_chat` (30 messages) | 79 ms | ≈2,900 tokens |
| `search_messages`, local cache | 337 ms | ≈1,500 tokens |
| `list_chats` (30 chats) | 582 ms | ≈2,700 tokens |
| `agenda` (today) | 935 ms | ≈1,200 tokens |
| `search_messages`, Teams' search | 1446 ms | ≈280 tokens |

Ready in 3 ms; 8 MB and no CPU at rest; 14 MB and 9.6% of a core while
answering. `read_chat`'s 30 messages of a group chat (the most recently
active one, read only) are ≈2,900 tokens; the same messages as Teams'
chat service sends them are ≈11,200 (3.8×): an agent reading the API
directly would pay that, before any HTML is stripped. Tokens are
estimated as bytes / 4: no tokenizer leaves the machine.

```
cargo build --release -p ttuyrmsh-cli
python3 -I bench/mcp.py [--runs 5] [--idle 30] [--limit 30] [--tokens-chat group|<id>] [--json out.json]
```

## The TUI against Teams web

`bench.py` runs the same scenario on both, on this machine, in your Notes
chat only (opening other chats would mark them read):

1. **start-up**: until the chat list is usable, best and median of
   `--runs` fresh starts. ttuyrmsh is timed from the process start (its
   list comes from the disk cache, then refreshes); Teams web from the
   navigation, with Chrome already running (its caches warm too).
2. **open Notes**: until its messages are on screen (Teams web: away to
   Saved, then back).
3. **idle**: CPU and memory over `--idle` seconds on Notes.
4. **incoming**: `--incoming` messages sent to Notes by `ttuyrmsh send`,
   one every 4 s: how long until each shows, CPU meanwhile. They are
   deleted afterwards.
5. **scroll**: 15 pages up through Notes' history.

The TUI runs with `--no-backfill`: the history backfill is a one-off
download in the background, not the app at rest.

CPU is user + system time of the app's whole process tree over wall
time, in % of one core. Memory is PSS (each shared page split between the
processes mapping it, so Chrome's processes are not counted several
times) summed over the tree; RSS is given too.

```
cargo build --release
python3 -I bench/bench.py [--runs 3] [--idle 60] [--incoming 5] [--only tui|web] [--json out.json]
```

It prints numbers only: no message text, names or ids. Needs `pexpect`,
Chrome, and a ttuyrmsh login: Teams web runs headless on ttuyrmsh's
browser profile, so that window must be closed meanwhile.

Caveats: headless Chrome draws without a screen, so a real Teams window
(or the desktop app, also Chromium) adds a GPU process and some memory on
top; the numbers for Teams web are a floor. The TUI is measured inside a
pty without a terminal emulator, whose cost depends on the terminal.

### 2026-12-14

2026-12-14, Intel Core 7 150U (12 threads), 30 GB, Linux 7.0; ttuyrmsh
release build, Chrome stable headless; 3 start-ups, 60 s idle, 5 incoming
messages.

|                                | ttuyrmsh       | Teams web          |
|--------------------------------|----------------|--------------------|
| start-up to a usable chat list | 0.09 s         | 3.5 s              |
| open Notes                     | 0.08 s         | 0.39 s             |
| idle CPU (% of one core)       | 0.2%           | 8.5%               |
| CPU while messages arrive      | 0.2%           | 19.8%              |
| CPU scrolling the history      | 0.7%           | 14.9%              |
| memory (PSS)                   | 43 MB          | 1027 MB (peak 1478)|
| memory (RSS, summed)           | 46 MB          | 2000 MB            |
| processes                      | 2              | 14                 |
| new message on screen after    | 0.42–0.49 s    | 0.54–0.72 s        |

Roughly 25× less memory and 40× less CPU at rest. Notes' history is
short: the scroll numbers say little about long chats.

## The GUI

`gui.py` measures `crates/ttuyrmsh-gui`, a Teams-like window in a system
webview (Tauri; WebKitGTK on Linux), on the same meters. Start-up, idle and
scrolling run offline (from the disk cache), so they measure what an
HTML/CSS front-end costs, not the network; `--incoming` runs it live and
sends to your Notes, as `bench.py` does.

```
cargo build --release -p ttuyrmsh-cli -p ttuyrmsh-gui     # needs libwebkit2gtk-4.1-dev
python3 -I bench/gui.py [--runs 5] [--idle 30] [--chat 48:notes] [--scroll 15] [--incoming 5] [--send 5] [--visible]
```

`--send` types and sends to Notes from the GUI's composer, timing each until
the service's copy replaces the echo (0.37–0.45 s), and deletes them. The
windows go to an offscreen Broadway display (GTK's own) unless `--visible`:
the numbers match the desktop's (215 MB against 213 at rest), and nobody's
screen is taken over. WebKit lays the page out badly there, so for a look
at it `bench/shot.py --out file.png` opens the page in a headless Chrome
with made-up chats (Ana, Bia, Caio) instead: no window, no real data.

### 2026-12-15

Same machine (under load, load average 6–9: start-up varies
0.45–1.0 s with it, paging CPU 14–33%), release build, Wayland:

|                                    | TUI      | GUI spike                  | Teams web    |
|------------------------------------|----------|----------------------------|--------------|
| start-up to a usable chat list     | 0.09 s   | 0.9 s (median 1.1)         | 3.5 s        |
| memory at rest (PSS)               | 43 MB    | 213 MB                     | 1027 MB      |
| idle CPU, after the first 10 s     | 0.2%     | 0.03%                      | 8.5%         |
| 1,239 messages of a long chat read | –        | 238 MB, 300 in the page    | –            |
| CPU paging up, one page per 0.5 s  | 0.7%     | 14–18%                     | 14.9%        |
| binary                             | 10 MB    | 9.5 MB                     | –            |
| live: new message on screen after  | 0.42–0.49 s | 0.57–0.69 s (send included) | 0.54–0.72 s |
| live: CPU while messages arrive    | 0.2%     | 4.3%                       | 19.8%        |
| live: memory (PSS)                 | 43 MB    | 245 MB                     | 1027 MB      |

Later the same day, with the GUI doing what the TUI does (sections,
search, panels, people, notifications, Claude): 224 MB at rest (0.07%
CPU), start-up 1.0 s (median 1.1), 243 MB after 30 pages up a chat,
sends confirmed after 0.36–0.56 s. The features cost about 10 MB at rest.

Where the 213 MB go: WebKit's web process ~115 MB (its own code ~55 MB,
Mesa's LLVM 21 MB, heap and JS ~35 MB), the app's process ~75 MB (GTK,
WebKit's UI side, Mesa's LLVM again), the network process 16 MB. WebKit
loads Mesa (EGL) even with GPU compositing off; no setting found keeps it
out.

What moved the numbers:

- GPU compositing off: -40 MB, no visible cost for a list of text.
- JSC's JIT off: -8 MB at rest, -16 MB in long chats; paging costs ~4
  points more CPU.
- The first chat list comes with the page (an initialization script)
  instead of over IPC: the first IPC call waits 200–330 ms while WebKit is
  still loading the page.
- Font names the system lacks ("Segoe UI Variable", "-apple-system", ...)
  cost ~0.3 s of fontconfig fallback at the first layout: the stack is now
  `"Segoe UI", system-ui, sans-serif`.
- A window of at most 300 messages in the page, the rest let go and read
  back from the cache: without it a long chat grew ~78 KB per message.
- WebKit stays busy for ~10 s after the first paint (8–10% CPU); the idle
  measure starts after that.

## Screenshots

`shot.py` opens the GUI's page in a headless Chrome with a mocked backend
and made-up chats (`--scene`, `--theme dark`, `--lang pt`).
`tuishot.py` makes a made-up home (`cargo build --profile fast -p
ttuyrmsh-core --example demo`), runs the TUI on it in a pty with every
request sent to a dead proxy, and draws its screen as a PNG:

```
python3 -I bench/shot.py --scene frame --out docs/img/gui.png
python3 -I bench/tuishot.py --rows 38 --keys '\x1b[B\r' --out docs/img/tui.png
```
