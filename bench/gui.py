#!/usr/bin/env python3
"""The GUI spike (crates/ttuyrmsh-gui) on the same /proc meters as bench.py.

Read-only and offline: the GUI draws from the disk cache and sends nothing.
Prints numbers only. Run in a desktop session:

    cargo build --release -p ttuyrmsh-gui
    python3 -I bench/gui.py [--runs 3] [--idle 30] [--chat 48:notes] [--scroll 15]
"""
import argparse, json, os, re, statistics, subprocess, sys, threading, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bench import Meter  # noqa: E402

READY = re.compile(r"ttuyrmsh-gui: (.+) at ([\d.]+) s")


def start(binary, chat, scroll):
    env = dict(os.environ, TTUYRMSH_GUI_OPEN=chat, TTUYRMSH_GUI_SCROLL=str(scroll))
    p = subprocess.Popen([binary], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
    marks, lock = {}, threading.Lock()

    def read():
        for line in p.stderr:
            m = READY.search(line)
            if m:
                with lock:
                    marks[m.group(1)] = float(m.group(2))
    threading.Thread(target=read, daemon=True).start()
    return p, marks


def wait(marks, pred, timeout=60):
    end = time.time() + timeout
    while time.time() < end:
        hit = [k for k in list(marks) if pred(k)]
        if hit:
            return hit[0], marks[hit[0]]
        time.sleep(0.02)
    raise TimeoutError("the GUI never reported")


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--idle", type=int, default=30)
    ap.add_argument("--chat", default="48:notes")
    ap.add_argument("--scroll", type=int, default=15)
    ap.add_argument("--bin", default=os.path.join(here, "..", "target", "release", "ttuyrmsh-gui"))
    ap.add_argument("--json")
    a = ap.parse_args()

    lists, opens = [], []
    for _ in range(a.runs):
        p, marks = start(a.bin, a.chat, 0)
        lists.append(wait(marks, lambda k: k == "chat list")[1])
        opens.append(wait(marks, lambda k: k == "chat open")[1])
        p.terminate(); p.wait()

    p, marks = start(a.bin, a.chat, 0)
    wait(marks, lambda k: k == "chat open")
    time.sleep(15)  # WebKit keeps busy for ~10 s after the first paint
    m = Meter(p.pid); m.start(); m.hold(a.idle)
    idle = m.stop()
    p.terminate(); p.wait()

    p, marks = start(a.bin, a.chat, a.scroll)
    wait(marks, lambda k: k == "chat open")
    m = Meter(p.pid); m.start()
    key, _ = wait(marks, lambda k: k.startswith("scrolled"), timeout=120)
    m.sample(); time.sleep(2)
    scrolled = m.stop()
    p.terminate(); p.wait()

    res = {
        "start_list_s": [min(lists), statistics.median(lists)],
        "start_chat_s": [min(opens), statistics.median(opens)],
        "idle": idle,
        "scroll": dict(scrolled, messages=int(key.split()[1]), in_page=int(key.split()[3])),
    }
    print(f"start-up to chat list  best {min(lists):.2f} s, median {statistics.median(lists):.2f} s")
    print(f"start-up to open chat  best {min(opens):.2f} s, median {statistics.median(opens):.2f} s")
    print(f"idle {a.idle} s            CPU {idle['cpu_pct']}%, PSS {idle['pss_mb']} MB, RSS {idle['rss_mb']} MB, {idle['procs']} processes")
    print(f"after {a.scroll} pages up    {res['scroll']['messages']} messages read ({res['scroll']['in_page']} in the page), PSS {scrolled['pss_mb']} MB (peak {scrolled['peak_pss_mb']}), CPU {scrolled['cpu_pct']}%")
    if a.json:
        json.dump(res, open(a.json, "w"), indent=1)


if __name__ == "__main__":
    main()
