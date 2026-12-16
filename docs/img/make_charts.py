"""Draws the README's benchmark charts from bench/results.json.

  python3 -I docs/img/make_charts.py

Static SVG, light and dark by prefers-color-scheme. results.json holds
numbers only, assembled from bench.py, gui.py and mcp.py runs (their
--json files): see bench/README.md.
"""
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
R = json.load(open(os.path.join(HERE, "..", "..", "bench", "results.json")))

STYLE = """<style>
  .bg{fill:#ffffff} .t1{fill:#191919} .t2{fill:#666666} .grid{stroke:#e2e2e2}
  .tui{fill:#257de0} .gui{fill:#2a9d8f} .mcp{fill:#8a63d2} .web{fill:#f47230}
  text{font-family:-apple-system,'Segoe UI',Helvetica,Arial,sans-serif}
  @media (prefers-color-scheme: dark){
    .bg{fill:#0d1117} .t1{fill:#efefef} .t2{fill:#9c9c9c} .grid{stroke:#30363d}
    .tui{fill:#338ced} .gui{fill:#3bb3a3} .mcp{fill:#a07ee6} .web{fill:#e76624}
  }
</style>"""

NAMES = {"tui": "TUI", "gui": "GUI", "mcp": "MCP server", "web": "Teams web"}

W, PAD, LABEL, BAR, GAP = 760, 24, 110, 18, 6


def bar(x, y, w, cls):
    # rounded at the data end only
    w = max(w, 3)
    r = min(4, w / 2)
    return (f'<path class="{cls}" d="M{x},{y} h{w - r} a{r},{r} 0 0 1 {r},{r} '
            f'v{BAR - 2 * r} a{r},{r} 0 0 1 -{r},{r} h-{w - r} z"/>')


def metrics():
    t, g, m, w = R["tui"], R["gui"], R["mcp"], R["web"]
    return [
        ("Memory at rest (PSS)", "{:.0f} MB",
         [("tui", t["pss_mb"]), ("gui", g["pss_mb"]), ("mcp", m["pss_mb"]), ("web", w["pss_mb"])]),
        ("Start-up to a usable chat list", "{:.2f} s",
         [("tui", t["start_s"]), ("gui", g["start_s"]), ("web", w["start_s"])]),
        ("CPU at rest (% of one core)", "{:.2f}%",
         [("tui", t["idle_cpu"]), ("gui", g["idle_cpu"]), ("mcp", m["idle_cpu"]), ("web", w["idle_cpu"])]),
        ("CPU while messages arrive", "{:.1f}%",
         [("tui", t["live_cpu"]), ("gui", g["live_cpu"]), ("web", w["live_cpu"])]),
    ]


def bench():
    ms = metrics()
    h = PAD + 34 + sum(30 + len(rows) * (BAR + GAP) + 18 for _, _, rows in ms)
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h}" '
           f'viewBox="0 0 {W} {h}" role="img" aria-label="ttuyrmsh\'s TUI, GUI and MCP server against Teams web">',
           STYLE, f'<rect class="bg" width="{W}" height="{h}" rx="8"/>']
    lx = PAD
    for cls in ("tui", "gui", "mcp", "web"):
        name = NAMES[cls] + (" (headless Chrome)" if cls == "web" else "")
        out.append(f'<rect class="{cls}" x="{lx}" y="{PAD}" width="12" height="12" rx="3"/>')
        out.append(f'<text class="t1" x="{lx + 18}" y="{PAD + 11}" font-size="13">{name}</text>')
        lx += 18 + 7.4 * len(name) + 26
    plot = W - PAD * 2 - LABEL - 90
    y = PAD + 34
    for title, fmt, rows in ms:
        out.append(f'<text class="t1" x="{PAD}" y="{y + 14}" font-size="14" font-weight="600">{title}</text>')
        top = y + 26
        x0 = PAD + LABEL
        biggest = max(v for _, v in rows)
        out.append(f'<line class="grid" x1="{x0}" x2="{x0}" y1="{top - 4}" '
                   f'y2="{top + len(rows) * (BAR + GAP) - GAP + 4}" stroke-width="1"/>')
        for i, (cls, v) in enumerate(rows):
            by = top + i * (BAR + GAP)
            w = plot * v / biggest
            out.append(f'<text class="t2" x="{x0 - 10}" y="{by + 13}" font-size="13" text-anchor="end">{NAMES[cls]}</text>')
            out.append(bar(x0, by, w, cls))
            out.append(f'<text class="t1" x="{x0 + max(w, 3) + 8}" y="{by + 13}" font-size="13">{fmt.format(v)}</text>')
        y = top + len(rows) * (BAR + GAP) + 18
    out.append("</svg>")
    return "\n".join(out)


def race():
    """All start at once, in real time; the loop waits 1.5 s, then repeats."""
    lanes = [("tui", R["tui"]["start_s"]), ("gui", R["gui"]["start_s"]), ("web", R["web"]["start_s"])]
    slowest = max(t for _, t in lanes)
    rest = 1.5
    total = slowest + rest
    h = 60 + 36 * len(lanes) + 30
    plot = W - PAD * 2 - LABEL - 120
    x0 = PAD + LABEL
    keys = "".join(f'''
  .g{k}{{animation-name:g{k}}} .d{k}{{animation-name:d{k}}}
  @keyframes g{k}{{0%{{transform:scaleX(0)}} {100 * t / total:.2f}%{{transform:scaleX(1)}} 100%{{transform:scaleX(1)}}}}
  @keyframes d{k}{{0%{{opacity:0}} {100 * t / total:.2f}%{{opacity:1}} 100%{{opacity:1}}}}''' for k, (_, t) in enumerate(lanes))
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h}" viewBox="0 0 {W} {h}" role="img" '
           f'aria-label="Start-up race in real time: ' + ", ".join(f"{NAMES[c]} {t:g} s" for c, t in lanes) + '">',
           STYLE.replace("</style>", f"""
  .grow{{transform-box:fill-box;transform-origin:left center;animation:g {total}s linear infinite}}
  .done{{animation:d {total}s step-end infinite;opacity:0}}{keys}
</style>"""), f'<rect class="bg" width="{W}" height="{h}" rx="8"/>',
           f'<text class="t1" x="{PAD}" y="{PAD + 14}" font-size="14" font-weight="600">Start-up to a usable chat list, in real time</text>']
    top = PAD + 36
    for k, (cls, t) in enumerate(lanes):
        by = top + k * 36
        w = plot * t / slowest
        out.append(f'<text class="t2" x="{x0 - 10}" y="{by + 13}" font-size="13" text-anchor="end">{NAMES[cls]}</text>')
        out.append(f'<g class="grow g{k}">{bar(x0, by, w, cls)}</g>')
        out.append(f'<text class="t1 done d{k}" x="{x0 + max(w, 3) + 8}" y="{by + 13}" font-size="13">{t:g} s ✓</text>')
    out.append(f'<text class="t2" x="{PAD}" y="{h - 14}" font-size="12">Best of 3 fresh starts, same machine; '
               f'Teams web timed from navigation with Chrome already running.</text>')
    out.append("</svg>")
    return "\n".join(out)


for name, svg in (("bench.svg", bench()), ("startup.svg", race())):
    with open(os.path.join(HERE, name), "w") as f:
        f.write(svg + "\n")
