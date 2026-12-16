#!/usr/bin/env python3
"""A screenshot of the terminal UI with made-up chats: no real data, no
window, nothing sent anywhere.

It makes a demo home (the `demo` example of ttuyrmsh-core: Ana, Bia and
Caio talking about a release), runs the TUI on it in a pty with every
request sent to a dead proxy, reads the screen through bench/vt.py and
draws it as HTML in a headless Chrome.

    cargo build --profile fast -p ttuyrmsh-cli && cargo build --profile fast -p ttuyrmsh-core --example demo
    python3 -I bench/tuishot.py --out docs/img/tui.png [--keys "…"] [--cols 150 --rows 42]
"""
import argparse, base64, html, json, os, re, subprocess, sys, tempfile, time, urllib.request

import pexpect

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vt import Screen, width  # noqa: E402
from shot import chrome  # noqa: E402

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")

# a dark terminal theme (the 16 ANSI colors), then xterm's 256
BASE16 = ["#1b1e28", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf",
          "#5c6370", "#ef7b85", "#a9d48a", "#f0cd8c", "#7cbcf5", "#d38fe6", "#6cc6d1", "#e6e8ee"]
FG, BG = "#d7dae0", "#1b1e28"


def xterm(n):
    if n < 16:
        return BASE16[n]
    if n < 232:
        n -= 16
        v = [0, 95, 135, 175, 215, 255]
        return "#%02x%02x%02x" % (v[n // 36], v[n // 6 % 6], v[n % 6])
    g = 8 + 10 * (n - 232)
    return "#%02x%02x%02x" % (g, g, g)


def color(a):
    v = a[2:]
    return v if v.startswith("#") else xterm(int(v))


def to_html(screen, rows_shown):
    rows = []
    for y in range(rows_shown):
        out, run, cur = [], "", None
        for x in range(screen.cols):
            ch = screen.g[y][x]
            if ch == "":
                continue
            a = screen.a[y][x]
            if a != cur and run:
                out.append(span(cur, run)); run = ""
            cur = a
            run += ch
        if run:
            out.append(span(cur, run))
        rows.append("".join(out))
    return "\n".join(rows)


def span(attr, text):
    attrs = set((attr or "").split(",")) - {""}
    fg = next((color(a) for a in attrs if a.startswith("fg")), FG)
    bg = next((color(a) for a in attrs if a.startswith("bg")), None)
    if "r" in attrs:
        fg, bg = bg or BG, fg
    css = [f"color:{fg}"]
    if bg:
        css.append(f"background:{bg}")
    if "b" in attrs:
        css.append("font-weight:700")
    if "i" in attrs:
        css.append("font-style:italic")
    if "d" in attrs:
        css.append("opacity:.6")
    deco = [d for k, d in (("u", "underline"), ("s", "line-through")) if k in attrs]
    if deco:
        css.append("text-decoration:" + " ".join(deco))
    # wide characters (emoji) take exactly two cells, whatever the font says
    body = "".join(f'<span class=w>{html.escape(c)}</span>' if width(c) == 2 else html.escape(c) for c in text)
    return f'<span style="{";".join(css)}">{body}</span>'


PAGE = """<!doctype html><meta charset=utf-8><style>
html,body{{margin:0;background:transparent}}
.win{{margin:28px;border-radius:12px;overflow:hidden;box-shadow:0 18px 50px rgba(0,0,0,.35);display:inline-block;background:{bg}}}
.bar{{height:34px;background:#2a2e3b;display:flex;align-items:center;gap:8px;padding:0 14px}}
.bar i{{width:12px;height:12px;border-radius:50%;display:block}}
.bar b{{flex:1;text-align:center;color:#9aa1b1;font:500 13px system-ui,sans-serif;margin-right:50px}}
pre .w{{display:inline-block;width:2ch;text-align:center;overflow:hidden;vertical-align:top}}
pre{{margin:0;padding:12px 14px;font:15px/1.17 'JetBrains Mono','DejaVu Sans Mono','Noto Sans Mono',monospace;color:{fg};background:{bg};white-space:pre}}
</style><div class=win><div class=bar><i style="background:#ff5f57"></i><i style="background:#febc2e"></i><i style="background:#28c840"></i><b>ttuyrmsh</b></div><pre>{body}</pre></div>"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--cols", type=int, default=150)
    ap.add_argument("--rows", type=int, default=40)
    ap.add_argument("--keys", default="", help="keys to type once the list is up (\\r for Enter)")
    ap.add_argument("--status", dest="no_status", action="store_false", help="keep the status line")
    ap.add_argument("--bin", default=os.path.join(ROOT, "target", "fast", "ttuyrmsh"))
    ap.add_argument("--demo", default=os.path.join(ROOT, "target", "fast", "examples", "demo"))
    a = ap.parse_args()

    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as home:
        subprocess.run([a.demo, home], check=True, stdout=subprocess.DEVNULL)
        env = {k: os.environ[k] for k in ("PATH",) if k in os.environ}
        env.update(HOME=home, TERM="xterm-256color", LANG="C.UTF-8", COLORTERM="truecolor",
                   XDG_DATA_HOME=f"{home}/data", XDG_CACHE_HOME=f"{home}/cache", XDG_CONFIG_HOME=f"{home}/config",
                   # every request dies here: nothing leaves the machine
                   HTTPS_PROXY="http://127.0.0.1:9", HTTP_PROXY="http://127.0.0.1:9", ALL_PROXY="http://127.0.0.1:9",
                   NO_PROXY="")
        s = Screen(a.cols, a.rows)
        p = pexpect.spawn(a.bin, ["--no-notify", "--no-backfill"], dimensions=(a.rows, a.cols), encoding="utf-8", env=env)

        def pump(sec):
            end = time.time() + sec
            while time.time() < end:
                try:
                    s.feed(p.read_nonblocking(1 << 16, timeout=0.05))
                except pexpect.TIMEOUT:
                    pass
                except pexpect.EOF:
                    return

        pump(2.5)
        # an escape sequence goes in one piece, or it reads as Esc
        for k in re.findall(r"\x1b\[[0-9;]*[A-Za-z~]|.", a.keys.encode().decode("unicode_escape"), re.S):
            p.send(k)
            pump(0.15)
        pump(1.5)
        # the status line only tells that every request hit the dead proxy
        body = to_html(s, a.rows - 1 if a.no_status else a.rows)
        if os.environ.get("TUISHOT_TEXT"):
            print(s.text())
        p.sendcontrol("c")
        pump(0.3)
        p.terminate(force=True)

        page = os.path.join(home, "tui.html")
        open(page, "w").write(PAGE.format(body=body, fg=FG, bg=BG))
        prof = os.path.join(home, "chrome")
        os.mkdir(prof)
        proc, ws = chrome(prof, 1800, 1200)
        try:
            ws.call("Page.navigate", {"url": "file://" + page})
            time.sleep(1)
            box = ws.js("(() => { const r = document.querySelector('.win').getBoundingClientRect(); return [r.width, r.height]; })()")
            shot = ws.call("Page.captureScreenshot", {"format": "png", "clip": {"x": 0, "y": 0, "width": box[0] + 56, "height": box[1] + 56, "scale": 1}})
            open(a.out, "wb").write(base64.b64decode(shot["result"]["data"]))
            print(a.out)
        finally:
            proc.terminate()
            proc.wait(timeout=10)


if __name__ == "__main__":
    main()
