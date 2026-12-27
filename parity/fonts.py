"""Compare the glyphs in two folders of `fonts` stage results."""

import io
import json
import sys
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.ttLib import TTFont


def glyphs(data):
    font = TTFont(io.BytesIO(bytes.fromhex(data)))
    shapes = font.getGlyphSet()
    out = []
    for name in font.getGlyphOrder():
        pen = DecomposingRecordingPen(shapes)
        if {"glyf", "CFF ", "CFF2"} & set(font.keys()):
            shapes[name].draw(pen)
        out.append((shapes[name].width, pen.value))
    maps = [table.cmap for table in font["cmap"].tables] if "cmap" in font else []
    order = {name: i for i, name in enumerate(font.getGlyphOrder())}
    return out, sorted({(code, order[name]) for table in maps for code, name in table.items()})


def distance(a, b):
    """The largest distance between two glyphs, or None if they differ in kind."""
    if [op for op, _ in a[1]] != [op for op, _ in b[1]]:
        return None
    worst = abs(a[0] - b[0])
    for (_, points), (_, others) in zip(a[1], b[1]):
        if len(points) != len(others):
            return None
        for p, q in zip(points, others):
            if (p is None) != (q is None):
                return None
            if p is not None:
                worst = max(worst, abs(p[0] - q[0]), abs(p[1] - q[1]))
    return worst


corpus, reference, port = map(Path, sys.argv[1:])
wanted = {f"{p.relative_to(corpus)}.json" for p in corpus.rglob("*") if p.is_file()}
files = fonts = drawn = failures = errors = 0
worst = 0
for side in (reference, port):
    found = {str(p.relative_to(side)) for p in side.rglob("*") if p.is_file()}
    for name in sorted(found ^ wanted):
        failures += 1
        print(name, "extra file" if name in found else "missing file", "in", side)
for name in sorted(wanted):
    path, ours = reference / name, port / name
    if not path.exists() or not ours.exists():
        continue
    a, b = json.loads(path.read_text()), json.loads(ours.read_text())
    files += 1
    if "error" in a or "error" in b:
        errors += 1
        if a != b:
            failures += 1
            print(name, a.get("error"), b.get("error"))
        continue
    a, b = a["fonts"], b["fonts"]
    if len(a) != len(b):
        failures += 1
        print(name, "fonts:", len(a), len(b))
        continue
    for i, (x, y) in enumerate(zip(a, b)):
        fonts += 1
        (x, x_map), (y, y_map) = glyphs(x), glyphs(y)
        if len(x) != len(y) or x_map != y_map:
            failures += 1
            print(name, i, "glyphs:", len(x), len(y), "same characters:", x_map == y_map)
            continue
        found = [distance(p, q) for p, q in zip(x, y)]
        drawn += len(found)
        bad = [j for j, d in enumerate(found) if d is None or d > 1]
        worst = max([worst, *(d for d in found if d is not None)])
        if bad:
            failures += 1
            print(name, i, "glyphs that differ:", bad[:5], [found[j] for j in bad[:5]])
print(f"{files} files ({errors} fail on both sides), {fonts} fonts, {drawn} glyphs, {failures} failures, largest distance {worst}")
sys.exit(failures > 0 or not fonts)
