# ttuyrmsh against Teams web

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

## Results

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
