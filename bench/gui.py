#!/usr/bin/env python3
"""The GUI (crates/ttuyrmsh-gui) on the same /proc meters as bench.py.

Start-up, idle and scrolling run offline (the GUI draws from the disk
cache). `--incoming N` runs it live and sends N messages to your Notes
with `ttuyrmsh send`, timing each until it shows; they are deleted
afterwards. Prints numbers only. Run in a desktop session:

    cargo build --release -p ttuyrmsh-cli -p ttuyrmsh-gui
    python3 -I bench/gui.py [--runs 3] [--idle 30] [--chat 48:notes] [--scroll 15] [--incoming 5]
"""
import argparse, json, os, re, statistics, subprocess, sys, threading, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bench import Meter, NOTES, send_notes, delete_notes  # noqa: E402

READY = re.compile(r"ttuyrmsh-gui: (.+) at ([\d.]+) s")
# where windows go: a Broadway display (GTK's own, drawn nowhere) unless
# --visible, so a benchmark does not take over the desktop
DISPLAY_ENV = {}


def offscreen():
    """Starts broadwayd on a free display; returns it (stop with .terminate())."""
    for n in range(17, 40):
        if not os.path.exists(f"/run/user/{os.getuid()}/broadway{n + 1}.socket"):
            d = subprocess.Popen(["broadwayd", f":{n}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(0.5)
            DISPLAY_ENV.update(GDK_BACKEND="broadway", BROADWAY_DISPLAY=f":{n}")
            return d
    raise RuntimeError("no free Broadway display")


def start(binary, chat, scroll, live=False, send=0):
    env = dict(os.environ, TTUYRMSH_GUI_OPEN=chat, TTUYRMSH_GUI_SCROLL=str(scroll), TTUYRMSH_GUI_SEND=str(send),
               TTUYRMSH_GUI_NO_NOTIFY="1", TTUYRMSH_GUI_NO_BACKFILL="1", **DISPLAY_ENV)  # no popups on the desktop, nor history coming, while measuring
    if not live:
        env["TTUYRMSH_GUI_OFFLINE"] = "1"
    p = subprocess.Popen([binary], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
    marks, lock = {}, threading.Lock()

    def read():
        for line in p.stderr:
            m = READY.search(line)
            if m:
                with lock:
                    marks[m.group(1)] = float(m.group(2))
    threading.Thread(target=read, daemon=True).start()
    p.t0 = time.time()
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
    ap.add_argument("--incoming", type=int, default=0)
    ap.add_argument("--send", type=int, default=0, help="send this many from the GUI's composer to Notes, timing each until the service confirms it")
    ap.add_argument("--tui", default=os.path.join(here, "..", "target", "release", "ttuyrmsh"), help="for --incoming: the ttuyrmsh that sends")
    ap.add_argument("--visible", action="store_true", help="real windows on the desktop (default: an offscreen Broadway display)")
    ap.add_argument("--json")
    ap.add_argument("--no-agenda", action="store_true", help="without the calendar pane")
    a0 = ap.parse_known_args()[0]
    if a0.no_agenda:
        os.environ["TTUYRMSH_GUI_NO_AGENDA"] = "1"
    a = ap.parse_args()
    display = None if a.visible else offscreen()
    try:
        run(a)
    finally:
        if display:
            display.terminate()


def run(a):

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
    skey, _ = wait(marks, lambda k: k.startswith("scrolled"), timeout=120)
    m.sample(); time.sleep(2)
    scrolled = m.stop()
    p.terminate(); p.wait()

    shows, live = [], None
    if a.incoming:
        p, marks = start(a.bin, NOTES, 0, live=True)
        wait(marks, lambda k: k == "push up", timeout=60)
        time.sleep(12)  # past WebKit's busy start
        m = Meter(p.pid); m.start()
        ids = []
        try:
            for i in range(a.incoming):
                sent = time.time()
                mid = send_notes(a.tui, f"ttuyrmsh gui bench {i + 1}")
                ids.append(mid)
                if mid:
                    _, at = wait(marks, lambda k, mid=mid: k == f"live {mid}", timeout=60)
                    shows.append(p.t0 + at - sent)
                m.hold(max(0, 4 - (time.time() - sent)))
        finally:
            live = m.stop()
            p.terminate(); p.wait()
            delete_notes(a.tui, ids)

    confirms = []
    if a.send:
        p, marks = start(a.bin, NOTES, 0, live=True, send=a.send)
        ids = []
        try:
            for i in range(a.send):
                _, t_send = wait(marks, lambda k, i=i: k == f"sending {i + 1}", timeout=60)
                key, t_ok = wait(marks, lambda k: k.startswith("confirmed ") and k.split()[1] not in ids, timeout=60)
                ids.append(key.split()[1])
                confirms.append(t_ok - t_send)
        finally:
            p.terminate(); p.wait()
            delete_notes(a.tui, ids)

    sm = re.search(r"scrolled (\d+) messages, (\d+) in the page", skey)
    if not sm:
        raise RuntimeError(f"unexpected scroll mark: {skey!r}")
    res = {
        "start_list_s": [min(lists), statistics.median(lists)],
        "start_chat_s": [min(opens), statistics.median(opens)],
        "idle": idle,
        "scroll": dict(scrolled, messages=int(sm.group(1)), in_page=int(sm.group(2))),
    }
    print(f"start-up to chat list  best {min(lists):.2f} s, median {statistics.median(lists):.2f} s")
    print(f"start-up to open chat  best {min(opens):.2f} s, median {statistics.median(opens):.2f} s")
    print(f"idle {a.idle} s            CPU {idle['cpu_pct']}%, PSS {idle['pss_mb']} MB, RSS {idle['rss_mb']} MB, {idle['procs']} processes")
    print(f"after {a.scroll} pages up    {res['scroll']['messages']} messages read ({res['scroll']['in_page']} in the page), PSS {scrolled['pss_mb']} MB (peak {scrolled['peak_pss_mb']}), CPU {scrolled['cpu_pct']}%")
    if shows:
        res["incoming"] = dict(live, shown_after_s=[round(x, 2) for x in shows])
        print(f"incoming {len(shows)} messages  shown after {min(shows):.2f}–{max(shows):.2f} s (send included), CPU {live['cpu_pct']}%, PSS {live['pss_mb']} MB")
    if confirms:
        res["send_confirmed_s"] = [round(x, 2) for x in confirms]
        print(f"sent {len(confirms)} from the composer  confirmed after {min(confirms):.2f}–{max(confirms):.2f} s")
    if a.json:
        json.dump(res, open(a.json, "w"), indent=1)


if __name__ == "__main__":
    main()
