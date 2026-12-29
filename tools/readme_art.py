#!/usr/bin/env python3
"""tools/readme_art.py: writes the header, badges and chart of the README to
assets/readme, each for light and dark pages. When a fact changes, edit it here
and run this again. The times are from the four-thread table in docs/PORT.md."""
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "assets" / "readme"
MONO = "ui-monospace,SFMono-Regular,Menlo,Consolas,monospace"
SANS = "system-ui,-apple-system,sans-serif"
THEMES = {
    "light": dict(back="#fafbfc", line="#d0d7de", text="#1f2328", soft="#57606a", fill="#eaeef2", rust="#c2410c", bar="#afb8c1"),
    "dark": dict(back="#161b22", line="#30363d", text="#e6edf3", soft="#848d97", fill="#21262d", rust="#f0883e", bar="#484f58"),
}
# name, label, message, light, dark
BADGES = [
    ("license", "license", "Apache-2.0", "#0969DA", "#58A6FF"),
    ("port", "port of", "Marker 2.2.1", "#C2410C", "#F0883E"),
    ("python", "python needed", "none", "#1A7F37", "#3FB950"),
    ("platform", "tested on", "Linux, macOS, Windows", "#8250DF", "#A371F7"),
]
# document, seconds in Python, seconds here
TIMES = [
    ("SP 800-37, 183 pages", 50.3, 8.5),
    ("Census, 62 pages", 45.4, 11.2),
    ("NACA 1135, 12-page scan", 15.0, 4.7),
    ("ResNet, 12 pages", 14.2, 3.8),
    ("NIST ITL, 23 slides", 8.8, 1.2),
]


def svg(width, height, label, body):
    return (
        f'<svg width="{width}" height="{height}" viewBox="0 0 {width} {height}" xmlns="http://www.w3.org/2000/svg" '
        f'role="img" aria-label="{label}">\n{body}\n</svg>\n'
    )


def text(x, y, size, fill, words, font=SANS, more=""):
    return f'<text x="{x}" y="{y}" font-family="{font}" font-size="{size}" fill="{fill}"{more}>{words}</text>'


def header(t):
    parts = [
        f'<rect x="1" y="1" width="798" height="138" rx="12" fill="{t["back"]}" stroke="{t["line"]}"/>',
        text(44, 70, 42, t["text"], "marker-rs", MONO, ' font-weight="700"'),
        text(46, 104, 15, t["soft"], "Documents to Markdown, without Python"),
        # a page of a document, and its Markdown
        f'<rect x="486" y="24" width="82" height="92" rx="5" fill="{t["fill"]}" stroke="{t["line"]}" stroke-width="1.5"/>',
        f'<rect x="498" y="36" width="42" height="7" rx="2" fill="{t["soft"]}"/>',
        *(f'<rect x="498" y="{y}" width="{w}" height="3" rx="1.5" fill="{t["bar"]}"/>' for y, w in [(51, 58), (58, 52), (65, 56)]),
        f'<path d="M498 77h58v27h-58zM498 86h58M498 95h58M517 77v27M537 77v27" fill="none" stroke="{t["bar"]}" stroke-width="1.5"/>',
        f'<path d="M586 70h26m-8-8 8 8-8 8" fill="none" stroke="{t["rust"]}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>',
        f'<rect x="630" y="24" width="126" height="92" rx="5" fill="{t["fill"]}" stroke="{t["line"]}" stroke-width="1.5"/>',
        text(642, 46, 12, t["rust"], "# Title", MONO, ' font-weight="700"'),
        *(f'<rect x="642" y="{y}" width="{w}" height="3" rx="1.5" fill="{t["bar"]}"/>' for y, w in [(55, 98), (62, 84)]),
        *(text(642, y, 11, t["soft"], words, MONO) for y, words in [(82, "| a | b |"), (95, "|---|---|"), (108, "| 1 | 2 |")]),
    ]
    return svg(800, 140, "marker-rs: documents to Markdown, without Python", "\n".join(parts))


def badge(label, message, color, t):
    advance = 6.7  # of 11px monospace
    start = 24 + len(label) * advance + 8
    width = round(start + len(message) * advance + 10)
    parts = [
        f'<rect x="0.5" y="0.5" width="{width - 1}" height="21" rx="10.5" fill="none" stroke="{t["line"]}"/>',
        f'<circle cx="13.5" cy="11" r="3.5" fill="{color}"/>',
        text(24, 15, 11, t["soft"], label, MONO),
        text(round(start, 1), 15, 11, color, message, MONO, ' font-weight="600"'),
    ]
    return svg(width, 22, f"{label}: {message}", "\n".join(parts))


def chart(t):
    left, scale = 210, 520 / 50.3
    parts = [
        f'<rect x="1" y="1" width="798" height="{62 + 46 * len(TIMES)}" rx="12" fill="{t["back"]}" stroke="{t["line"]}"/>',
        text(24, 32, 14, t["text"], "Seconds to convert, mode fast, four processor threads", more=' font-weight="600"'),
        f'<rect x="566" y="22" width="11" height="11" rx="2" fill="{t["bar"]}"/>',
        text(583, 32, 13, t["soft"], "Marker (Python)"),
        f'<rect x="690" y="22" width="11" height="11" rx="2" fill="{t["rust"]}"/>',
        text(707, 32, 13, t["soft"], "marker-rs"),
    ]
    for i, (name, python, rust) in enumerate(TIMES):
        y = 54 + 46 * i
        parts.append(text(left - 12, y + 20, 13, t["text"], name, more=' text-anchor="end"'))
        for top, seconds, fill, ink in [(y, python, t["bar"], t["soft"]), (y + 16, rust, t["rust"], t["text"])]:
            width = round(seconds * scale, 1)
            parts.append(f'<rect x="{left}" y="{top}" width="{width}" height="13" rx="3" fill="{fill}"/>')
            parts.append(text(round(left + width + 7, 1), top + 11, 12, ink, seconds))
    label = "; ".join(f"{name}: {python} seconds in Python, {rust} here" for name, python, rust in TIMES)
    return svg(800, 64 + 46 * len(TIMES), label, "\n".join(parts))


OUT.mkdir(parents=True, exist_ok=True)
for theme, t in THEMES.items():
    (OUT / f"header-{theme}.svg").write_text(header(t))
    (OUT / f"times-{theme}.svg").write_text(chart(t))
    for name, label, message, light, dark in BADGES:
        (OUT / f"{name}-{theme}.svg").write_text(badge(label, message, light if theme == "light" else dark, t))
