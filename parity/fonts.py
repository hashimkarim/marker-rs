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


reference, port = map(Path, sys.argv[1:])
files = fonts = drawn = failures = 0
worst = 0
for path in sorted(reference.glob("*.json")):
    ours = port / path.name
    a = json.loads(path.read_text()).get("fonts")
    b = json.loads(ours.read_text()).get("fonts") if ours.exists() else None
    files += 1
    if a is None or b is None or len(a) != len(b):
        if a is not None or b is not None:
            failures += 1
            print(path.name, "fonts:", a and len(a), b and len(b))
        continue
    for i, (x, y) in enumerate(zip(a, b)):
        fonts += 1
        (x, x_map), (y, y_map) = glyphs(x), glyphs(y)
        if len(x) != len(y) or x_map != y_map:
            failures += 1
            print(path.name, i, "glyphs:", len(x), len(y), "same characters:", x_map == y_map)
            continue
        found = [distance(p, q) for p, q in zip(x, y)]
        drawn += len(found)
        bad = [j for j, d in enumerate(found) if d is None or d > 1]
        worst = max([worst, *(d for d in found if d is not None)])
        if bad:
            failures += 1
            print(path.name, i, "glyphs that differ:", bad[:5], [found[j] for j in bad[:5]])
print(f"{files} files, {fonts} fonts, {drawn} glyphs, {failures} failures, largest distance {worst}")
sys.exit(failures > 0)
