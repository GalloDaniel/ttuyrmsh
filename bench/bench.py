"""ttuyrmsh against Teams web, same machine, same chat (your Notes).

Prints numbers only: no message text, names or ids.

  python3 -I bench/bench.py [--runs 3] [--only tui|web] [--bin target/release/ttuyrmsh]

Scenario, for each app:
  1. start-up: until the chat list is usable (best of --runs fresh starts);
     Teams web is timed from navigation, with Chrome already running
  2. open Notes: until its messages are on screen
  3. idle: CPU and memory over --idle seconds on Notes
  4. incoming: --incoming messages sent to Notes by `ttuyrmsh send`, one
     every 4 s; time until each shows, CPU meanwhile (deleted afterwards)
  5. scroll: Page Up through the history, 15 pages; CPU and peak memory

Memory is PSS (shared pages split between the processes that map them),
summed over the app's process tree; RSS is given too. CPU is user+system
time of the tree over wall time, in % of one core.

Needs: pexpect; Chrome; a ttuyrmsh login (the TUI and its browser profile,
which Teams web uses here, headless).
"""
import argparse
import base64
import json
import os
import re
import socket
import statistics
import struct
import subprocess
import sys
import time
import urllib.request

import pexpect

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vt import Screen  # noqa: E402

PROFILE = os.path.expanduser("~/.cache/ttuyrmsh/browser-profile")
NOTES = "48:notes"
TICK = os.sysconf("SC_CLK_TCK")
COLS, ROWS = 160, 45


# ---------------------------------------------------------------- /proc

def children_of():
    kids = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            stat = open(f"/proc/{d}/stat").read()
        except OSError:
            continue
        ppid = int(stat.rsplit(")", 1)[1].split()[1])
        kids.setdefault(ppid, []).append(int(d))
    return kids


def tree(root):
    kids, out, todo = children_of(), [], [root]
    while todo:
        p = todo.pop()
        out.append(p)
        todo.extend(kids.get(p, []))
    return out


def ticks_by_pid(pids):
    out = {}
    for p in pids:
        try:
            f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
            out[p] = int(f[11]) + int(f[12])  # utime + stime
        except OSError:
            pass
    return out


def cpu_ticks(pids):
    return sum(ticks_by_pid(pids).values())


def memory_kb(pids):
    pss = rss = 0
    for p in pids:
        try:
            for line in open(f"/proc/{p}/smaps_rollup"):
                if line.startswith("Pss:"):
                    pss += int(line.split()[1])
                elif line.startswith("Rss:"):
                    rss += int(line.split()[1])
        except OSError:
            pass
    return pss, rss


class Meter:
    """CPU and memory of a process tree between start() and stop()."""

    def __init__(self, root):
        self.root = root

    def start(self):
        self.pids = tree(self.root)
        self.t0, self.c0 = time.time(), ticks_by_pid(self.pids)
        self.peak = (0, 0)
        self.sample()

    def sample(self):
        self.pids = tree(self.root)
        m = memory_kb(self.pids)
        self.peak = max(self.peak, m)
        self.last = m

    def stop(self):
        self.sample()
        wall = time.time() - self.t0
        # per process: one that exits meanwhile takes its ticks with it,
        # and must not count as negative time
        now = ticks_by_pid(self.pids)
        cpu = sum(t - self.c0.get(p, 0) for p, t in now.items()) / TICK
        return {
            "cpu_pct": round(100 * cpu / wall, 2),
            "cpu_s": round(cpu, 2),
            "wall_s": round(wall, 1),
            "pss_mb": round(self.last[0] / 1024, 1),
            "rss_mb": round(self.last[1] / 1024, 1),
            "peak_pss_mb": round(self.peak[0] / 1024, 1),
            "procs": len(self.pids),
        }

    def hold(self, seconds, every=1.0, tick=None):
        end = time.time() + seconds
        while time.time() < end:
            if tick:
                tick(min(every, max(0, end - time.time())))
            else:
                time.sleep(min(every, max(0, end - time.time())))
            self.sample()


# ---------------------------------------------------------------- sending

def send_notes(binary, text):
    out = subprocess.run([binary, "send", NOTES, text], capture_output=True, text=True, timeout=60).stdout
    m = re.search(r"(\d{10,})", out)
    return m.group(1) if m else None


def delete_notes(binary, ids):
    for mid in ids:
        if mid:
            subprocess.run([binary, "delete", NOTES, mid], capture_output=True, timeout=60)


# ---------------------------------------------------------------- the TUI

class Tui:
    def __init__(self, binary):
        self.binary = binary
        self.screen = Screen(COLS, ROWS)
        env = {k: os.environ[k] for k in ("HOME", "PATH", "XDG_RUNTIME_DIR") if k in os.environ}
        env.update(TERM="xterm-256color", LANG="C.UTF-8")
        self.t0 = time.time()
        # the history backfill is a one-off download in the background: it
        # would measure that, not the app at rest
        self.p = pexpect.spawn(binary, ["--no-backfill"], dimensions=(ROWS, COLS), encoding="utf-8", env=env)

    def pump(self, seconds):
        end = time.time() + seconds
        while True:
            try:
                self.screen.feed(self.p.read_nonblocking(1 << 16, timeout=0.02))
            except pexpect.TIMEOUT:
                pass
            except pexpect.EOF:
                return
            if time.time() >= end:
                return

    def wait(self, cond, timeout=60):
        t0 = time.time()
        while time.time() - t0 < timeout:
            self.pump(0.02)
            if cond(self.screen.text()):
                return time.time()
        raise TimeoutError("the TUI never got there")

    def keys(self, s):
        self.p.send(s)

    def quit(self):
        self.p.sendcontrol("c")
        self.pump(0.5)
        self.p.terminate(force=True)


def list_ready(text):
    # at least 5 chats with their time in the list pane
    left = [line[:38] for line in text.splitlines()]
    return sum(bool(re.search(r"\d\d[:/]\d\d│", line)) for line in left) >= 5


def notes_open(text):
    right = "\n".join(line[38:] for line in text.splitlines())
    return "notes to yourself" in right and "▄" in right


def bench_tui(args):
    res = {"startup_s": [], "open_s": []}
    for _ in range(args.runs):
        t = Tui(args.bin)
        res["startup_s"].append(round(t.wait(list_ready) - t.t0, 3))
        t.pump(2)
        t.keys("/(You)")  # Notes is titled "Your Name (You)", as in Teams
        t.pump(0.6)
        t0 = time.time()
        t.keys("\r")
        res["open_s"].append(round(t.wait(notes_open) - t0, 3))
        last = t
        if _ < args.runs - 1:
            t.quit()
    t = last
    m = Meter(t.p.pid)
    t.pump(5)
    m.start()
    m.hold(args.idle, tick=t.pump)
    res["idle"] = m.stop()
    res["incoming"] = incoming(args, m, lambda mk: (lambda text: mk in text), t.pump, lambda: t.screen.text())
    m.start()
    for _ in range(15):
        t.keys("\x1b[5~")
        t.pump(0.4)
        m.sample()
    t.pump(3)
    res["scroll"] = m.stop()
    t.quit()
    return res


def incoming(args, m, seen_by, pump, read):
    token = os.urandom(3).hex()
    lat, ids = [], []
    m.start()
    for n in range(args.incoming):
        mark = f"bench {token} {n}"
        sent = None
        mid = send_notes(args.bin, f"⏱ {mark}")
        sent = time.time()
        ids.append(mid)
        seen = None
        while time.time() - sent < 30:
            pump(0.05)
            if seen_by(mark)(read()):
                seen = time.time()
                break
        lat.append(round(seen - sent, 2) if seen else None)
        m.sample()
        pump(max(0, 4 - (time.time() - sent)))
    out = m.stop()
    out["latency_s"] = lat
    delete_notes(args.bin, ids)
    return out


# ---------------------------------------------------------------- Teams web

class WS:
    def __init__(self, url):
        host_port, path = url[len("ws://"):].split("/", 1)
        host, port = host_port.split(":")
        self.s = socket.create_connection((host, int(port)))
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall((f"GET /{path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\n"
                        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += self.s.recv(4096)
        self.rest = buf.split(b"\r\n\r\n", 1)[1]
        self.n = 0

    def _read(self, n):
        while len(self.rest) < n:
            chunk = self.s.recv(1 << 20)
            if not chunk:
                raise EOFError
            self.rest += chunk
        out, self.rest = self.rest[:n], self.rest[n:]
        return out

    def call(self, method, params=None):
        self.n += 1
        data = json.dumps({"id": self.n, "method": method, "params": params or {}}).encode()
        head = bytes([0x81])
        ln = len(data)
        if ln < 126:
            head += bytes([0x80 | ln])
        elif ln < 65536:
            head += bytes([0x80 | 126]) + struct.pack(">H", ln)
        else:
            head += bytes([0x80 | 127]) + struct.pack(">Q", ln)
        mask = os.urandom(4)
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
        while True:
            msg = self.recv()
            if msg.get("id") == self.n:
                return msg

    def recv(self):
        payload = b""
        while True:
            b0, b1 = self._read(2)
            ln = b1 & 0x7F
            if ln == 126:
                ln = struct.unpack(">H", self._read(2))[0]
            elif ln == 127:
                ln = struct.unpack(">Q", self._read(8))[0]
            payload += self._read(ln)
            if b0 & 0x80:
                return json.loads(payload)

    def js(self, expr):
        r = self.call("Runtime.evaluate", {"expression": expr, "returnByValue": True, "awaitPromise": True})
        return r.get("result", {}).get("result", {}).get("value")


class Web:
    def __init__(self):
        exe = "/usr/bin/google-chrome"
        ver = subprocess.run([exe, "--version"], capture_output=True, text=True).stdout.split()[-1]
        ua = f"Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{ver} Safari/537.36"
        try:
            os.remove(os.path.join(PROFILE, "DevToolsActivePort"))
        except FileNotFoundError:
            pass
        self.proc = subprocess.Popen(
            [exe, "--headless=new", f"--user-data-dir={PROFILE}", "--remote-debugging-address=127.0.0.1",
             "--remote-debugging-port=0", "--no-first-run", "--window-size=1600,1000", f"--user-agent={ua}",
             "about:blank"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        port = None
        for _ in range(200):
            try:
                port = open(os.path.join(PROFILE, "DevToolsActivePort")).read().split()[0]
                break
            except (FileNotFoundError, IndexError):
                time.sleep(0.05)
        tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list"))
        page = next(t for t in tabs if t["type"] == "page")
        self.ws = WS(page["webSocketDebuggerUrl"])
        self.ws.call("Page.enable")

    def wait(self, expr, timeout=90):
        t0 = time.time()
        while time.time() - t0 < timeout:
            if self.ws.js(expr):
                return time.time()
            time.sleep(0.05)
        raise TimeoutError("Teams web never got there")

    def quit(self):
        self.proc.terminate()
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()


WEB_LIST = 'document.querySelectorAll("[role=treeitem]").length >= 5'
WEB_MSGS = 'document.querySelectorAll("[data-tid=chat-pane-message]").length > 0'
NOTES_URL = "https://teams.microsoft.com/l/chat/48:notes/conversations"


TITLE = '(document.querySelector("[data-tid=chat-title]") || {}).innerText'


def bench_web(args):
    res = {"startup_s": [], "open_s": []}
    for i in range(args.runs):
        w = Web()
        try:
            last = i == args.runs - 1
            web_run(args, w, res, last)
        finally:
            w.quit()
    return res


def web_run(args, w, res, last):
    if True:
        t0 = time.time()
        w.ws.call("Page.navigate", {"url": NOTES_URL})
        res["startup_s"].append(round(w.wait(WEB_LIST) - t0, 3))
        w.wait(WEB_MSGS)
        time.sleep(3)
        # open Notes again from another view: its item in the list (the one
        # with the open chat's title), away to the first quick view (Saved),
        # then back
        w.ws.js(f'window.__title = {TITLE}; window.__notes = [...document.querySelectorAll("[role=treeitem]:not([aria-expanded])")].find(e => e.innerText.includes(window.__title)); true')
        if not w.ws.js("!!window.__notes"):
            raise RuntimeError("Notes is not in the chat list")
        w.ws.js('document.querySelector("[role=treeitem]:not([aria-expanded])").click(); true')
        w.wait(f'{TITLE} !== window.__title', 20)
        time.sleep(2)
        t0 = time.time()
        w.ws.js('window.__notes.click(); true')
        res["open_s"].append(round(w.wait(f'{TITLE} === window.__title && {WEB_MSGS}') - t0, 3))
        if not last:
            return
    m = Meter(w.proc.pid)
    time.sleep(5)
    m.start()
    m.hold(args.idle)
    res["idle"] = m.stop()
    # a page-side watch, so polling it costs nothing measurable
    w.ws.js('''window.__seen = {}; new MutationObserver(() => {
        for (const e of document.querySelectorAll("[data-tid=chat-pane-message]")) {
            const m = e.innerText.match(/bench [0-9a-f]{6} \\d+/); if (m && !window.__seen[m[0]]) window.__seen[m[0]] = Date.now(); }
      }).observe(document.body, {childList: true, subtree: true}); true''')

    def seen_by(mark):
        return lambda seen: mark in seen

    res["incoming"] = incoming(args, m, seen_by, time.sleep, lambda: w.ws.js("Object.keys(window.__seen).join('|')") or "")
    m.start()
    for _ in range(15):
        w.ws.js('(() => { const v = document.querySelector("[data-tid=message-pane-list-viewport]"); if (v) v.scrollTop -= v.clientHeight; return true; })()')
        time.sleep(0.4)
        m.sample()
    time.sleep(3)
    res["scroll"] = m.stop()


# ---------------------------------------------------------------- report

def summary(name, r):
    rows = [f"## {name}",
            f"- start-up to a usable chat list: best {min(r['startup_s']):.2f} s, median {statistics.median(r['startup_s']):.2f} s ({len(r['startup_s'])} runs)",
            f"- open Notes: best {min(r['open_s']):.2f} s, median {statistics.median(r['open_s']):.2f} s"]
    for k in ("idle", "incoming", "scroll"):
        x = r[k]
        line = f"- {k}: CPU {x['cpu_pct']}% of a core ({x['cpu_s']} s in {x['wall_s']} s) · PSS {x['pss_mb']} MB (peak {x['peak_pss_mb']}) · RSS {x['rss_mb']} MB · {x['procs']} processes"
        if k == "incoming":
            line += f" · shown after {x['latency_s']} s"
        rows.append(line)
    return "\n".join(rows)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--idle", type=int, default=60)
    ap.add_argument("--incoming", type=int, default=5)
    ap.add_argument("--only", choices=["tui", "web"])
    ap.add_argument("--bin", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "release", "ttuyrmsh"))
    ap.add_argument("--json", help="write the raw numbers here")
    args = ap.parse_args()
    args.bin = os.path.abspath(args.bin)
    out = {}
    if args.only in (None, "tui"):
        out["ttuyrmsh"] = bench_tui(args)
        print(summary("ttuyrmsh", out["ttuyrmsh"]), flush=True)
    if args.only in (None, "web"):
        out["teams_web"] = bench_web(args)
        print(summary("Teams web (headless Chrome)", out["teams_web"]), flush=True)
    if args.json:
        json.dump(out, open(args.json, "w"), indent=1)


if __name__ == "__main__":
    main()
