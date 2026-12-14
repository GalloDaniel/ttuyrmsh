"""Draws the README's benchmark charts from bench/README.md's results.

  python3 -I docs/img/make_charts.py

Static SVG, light and dark by prefers-color-scheme.
"""
import os

HERE = os.path.dirname(os.path.abspath(__file__))
STYLE = """<style>
  .bg{fill:#ffffff} .t1{fill:#191919} .t2{fill:#666666} .grid{stroke:#e2e2e2}
  .s1{fill:#257de0} .s2{fill:#f47230}
  text{font-family:-apple-system,'Segoe UI',Helvetica,Arial,sans-serif}
  @media (prefers-color-scheme: dark){
    .bg{fill:#0d1117} .t1{fill:#efefef} .t2{fill:#9c9c9c} .grid{stroke:#30363d}
    .s1{fill:#338ced} .s2{fill:#e76624}
  }
</style>"""

# (title, unit, ttuyrmsh, teams web, format)
METRICS = [
    ("Start-up to a usable chat list", "faster", 0.09, 3.5, "{:.2f} s"),
    ("Memory (PSS)", "less", 43, 1027, "{:.0f} MB"),
    ("CPU at rest (% of one core)", "less", 0.2, 8.5, "{:.1f}%"),
    ("CPU while messages arrive", "less", 0.2, 19.8, "{:.1f}%"),
]

W, PAD, LABEL, BAR, GAP, PANEL = 720, 24, 110, 18, 6, 92


def bar(x, y, w, cls):
    # rounded at the data end only
    w = max(w, 3)
    r = min(4, w / 2)
    return (f'<path class="{cls}" d="M{x},{y} h{w - r} a{r},{r} 0 0 1 {r},{r} '
            f'v{BAR - 2 * r} a{r},{r} 0 0 1 -{r},{r} h-{w - r} z"/>')


def bench():
    h = PAD + 34 + PANEL * len(METRICS) + 4
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h}" '
           f'viewBox="0 0 {W} {h}" role="img" aria-label="ttuyrmsh against Teams web">',
           STYLE, f'<rect class="bg" width="{W}" height="{h}" rx="8"/>']
    # legend
    lx = PAD
    for cls, name in (("s1", "ttuyrmsh"), ("s2", "Teams web (headless Chrome)")):
        out.append(f'<rect class="{cls}" x="{lx}" y="{PAD}" width="12" height="12" rx="3"/>')
        out.append(f'<text class="t1" x="{lx + 18}" y="{PAD + 11}" font-size="13">{name}</text>')
        lx += 18 + 8 * len(name) + 28
    plot = W - PAD * 2 - LABEL - 90
    y = PAD + 34
    for title, word, a, b, fmt in METRICS:
        out.append(f'<text class="t1" x="{PAD}" y="{y + 14}" font-size="14" '
                   f'font-weight="600">{title}</text>')
        ratio = b / a
        out.append(f'<text class="t2" x="{W - PAD}" y="{y + 14}" font-size="13" '
                   f'text-anchor="end">{ratio:.0f}× {word}</text>')
        top = y + 26
        x0 = PAD + LABEL
        out.append(f'<line class="grid" x1="{x0}" x2="{x0}" y1="{top - 4}" '
                   f'y2="{top + 2 * BAR + GAP + 4}" stroke-width="1"/>')
        for i, (cls, name, v) in enumerate((("s1", "ttuyrmsh", a), ("s2", "Teams web", b))):
            by = top + i * (BAR + GAP)
            w = plot * v / b
            out.append(f'<text class="t2" x="{x0 - 10}" y="{by + 13}" font-size="13" '
                       f'text-anchor="end">{name}</text>')
            out.append(bar(x0, by, w, cls))
            out.append(f'<text class="t1" x="{x0 + max(w, 3) + 8}" y="{by + 13}" '
                       f'font-size="13">{fmt.format(v)}</text>')
        y += PANEL
    out.append("</svg>")
    return "\n".join(out)


def race():
    """Both start at once, in real time; the loop waits 1.5 s, then repeats."""
    tui, web, rest = 0.09, 3.5, 1.5
    total = web + rest
    h = 150
    plot = W - PAD * 2 - LABEL - 120
    x0 = PAD + LABEL
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h}" '
           f'viewBox="0 0 {W} {h}" role="img" aria-label="Start-up race: ttuyrmsh '
           f'0.09 s, Teams web 3.5 s, in real time">', STYLE.replace("</style>", f"""
  .grow{{transform-box:fill-box;transform-origin:left center;animation:g {total}s linear infinite}}
  .done{{animation:d {total}s step-end infinite;opacity:0}}
  {''.join(f'''
  .g{k}{{animation-name:g{k}}} .d{k}{{animation-name:d{k}}}
  @keyframes g{k}{{0%{{transform:scaleX(0)}} {100 * t / total:.2f}%{{transform:scaleX(1)}} 100%{{transform:scaleX(1)}}}}
  @keyframes d{k}{{0%{{opacity:0}} {100 * t / total:.2f}%{{opacity:1}} 100%{{opacity:1}}}}'''
           for k, t in ((1, tui), (2, web)))}
</style>"""), f'<rect class="bg" width="{W}" height="{h}" rx="8"/>',
           f'<text class="t1" x="{PAD}" y="{PAD + 14}" font-size="14" font-weight="600">'
           f'Start-up to a usable chat list, in real time</text>']
    top = PAD + 36
    for i, (k, cls, name, t) in enumerate(((1, "s1", "ttuyrmsh", tui), (2, "s2", "Teams web", web))):
        by = top + i * 36
        w = plot * t / web
        out.append(f'<text class="t2" x="{x0 - 10}" y="{by + 13}" font-size="13" '
                   f'text-anchor="end">{name}</text>')
        out.append(f'<g class="grow g{k}">{bar(x0, by, w, cls)}</g>')
        out.append(f'<text class="t1 done d{k}" x="{x0 + max(w, 3) + 8}" y="{by + 13}" '
                   f'font-size="13">{t:g} s ✓</text>')
    out.append(f'<text class="t2" x="{PAD}" y="{h - 14}" font-size="12">3 fresh starts, '
               f'same machine; Teams web timed from navigation with Chrome already running.</text>')
    out.append("</svg>")
    return "\n".join(out)


for name, svg in (("bench.svg", bench()), ("startup.svg", race())):
    with open(os.path.join(HERE, name), "w") as f:
        f.write(svg + "\n")
