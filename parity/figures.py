"""parity/figures.py <truth.json> <folder> [--mode fast] [--draw <folder>]

Converts the documents of parity/figures/<truth>.json with --extract_figures
and compares the pictures with the figures that a person marked: recall and
precision. A figure is found if pictures that lie in its `outer` box cover its
`core`. Pictures of what is marked `optional` (logos, icons, cover art) count
neither way.

With --found <json> --least <score> it scores the boxes that
parity/layout_model.py found, in place of the port's.
"""

import argparse
import base64
import io
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DATA = Path(os.environ["MARKER_RS_DATA"])
PROGRAMS = Path(os.environ.get("PARITY_PROGRAMS", DATA / "target/release"))


def shared(a, b):
    return max(0, min(a[2], b[2]) - max(a[0], b[0])) * max(0, min(a[3], b[3]) - max(a[1], b[1]))


def area(b):
    return max(0, b[2] - b[0]) * max(0, b[3] - b[1])


def covered(boxes, by):
    """The share of `boxes` that `by` covers, sampled."""
    points = [((b[0] + (b[2] - b[0]) * (x + 0.5) / 30), (b[1] + (b[3] - b[1]) * (y + 0.5) / 30)) for b in boxes for x in range(30) for y in range(30)]
    return sum(any(c[0] <= x <= c[2] and c[1] <= y <= c[3] for c in by) for x, y in points) / len(points)


def convert(args, file):
    out = Path(os.environ["TMPDIR"], "figures", args.mode, file.stem)
    command = [args.program, file, "--mode", args.mode, "--output_format", "json", "--output_dir", out, "--extract_figures"]
    shutil.rmtree(out, ignore_errors=True)
    ran = subprocess.run(command, capture_output=True, text=True)
    if ran.returncode:
        sys.exit(f"{file}: {ran.stderr[-500:]}")
    pages, found = json.loads((out / file.stem / f"{file.stem}.json").read_text())["children"], []

    def walk(block, page):
        if block["block_type"] in ("Figure", "Picture", "Diagram"):
            images = {k: v for k, v in (block["images"] or {}).items()}
            found.append({"page": page, "box": block["bbox"], "image": images.get(block["id"]), "html": block["html"]})
        for child in block["children"] or []:
            walk(child, page)

    for page in pages:
        walk(page, int(page["id"].split("/")[2]))
    return found


def detected(boxes, least):
    """The model's boxes from this score on, without those that lie in a larger one."""
    kept = []
    for b in boxes:
        if b["score"] >= least and not any(k["page"] == b["page"] and shared(k["box"], b["box"]) >= 0.8 * area(b["box"]) for k in kept):
            kept.append(b)
    return kept


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("truth", type=Path)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--mode", default="fast", choices=["fast", "no_ocr"])
    parser.add_argument("--draw", type=Path)
    parser.add_argument("--program", default=PROGRAMS / "marker_single")
    parser.add_argument("--found", type=Path)
    parser.add_argument("--least", type=float, default=0.5)
    args = parser.parse_args()
    truth = json.loads(args.truth.read_text())
    # Pages without a figure show what is taken for one.
    files = sorted(f.name for f in args.folder.glob("*.pdf"))
    if args.found:
        results = {f: detected(boxes, args.least) for f, boxes in json.loads(args.found.read_text()).items()}
    else:
        with ThreadPoolExecutor(4) as pool:
            results = dict(zip(files, pool.map(lambda f: convert(args, args.folder / f), files)))
    total = [0, 0, 0, 0]
    for file in files:
        marked = [t for t in truth if t["file"] == file]
        wanted, given, split, lines = 0, 0, 0, []
        pictures = results[file]
        for p in pictures:
            here = [t for t in marked if t["page"] == p["page"]]
            fits = [t for t in here if area(p["box"]) and shared(p["box"], t["outer"]) >= 0.85 * area(p["box"])]
            p["for"] = next((t for t in fits if "optional" not in t), None) or next(iter(fits), None)
        right = 0
        for t in marked:
            own = [p for p in pictures if p["for"] is t]
            share = covered(t["core"], [p["box"] for p in own])
            t["found"] = share >= 0.9
            for p in own:
                p["right"] = t["found"] or "optional" in t
            if "optional" in t:
                continue
            wanted += 1
            right += t["found"]
            split += max(0, len(own) - 1) if len(t["core"]) == 1 else 0
            if not t["found"]:
                lines.append(f"  missed: page {t['page']}, {t['what']}: {share:.0%} covered")
        needed = [p for p in pictures if not (p["for"] and "optional" in p["for"])]
        good = [p for p in needed if p.get("right")]
        lines += [f"  wrong: page {p['page']} {[round(v) for v in p['box']]}" for p in needed if not p.get("right")]
        if marked or pictures:
            print(f"{file}: {right} of {wanted} found, {len(good)} of {len(needed)} pictures right, {split} split, {len(pictures) - len(needed)} optional")
        print("\n".join(lines[:60])) if lines else None
        for i, v in enumerate((right, wanted, len(good), len(needed))):
            total[i] += v
        if args.draw:
            draw(args.draw, args.folder / file, marked, pictures)
    print(f"recall {total[0]}/{total[1]} = {total[0] / max(total[1], 1):.0%}, precision {total[2]}/{total[3]} = {total[2] / max(total[3], 1):.0%}")


def draw(folder, file, marked, pictures):
    """The pages with the marked boxes in green and the pictures in red."""
    import pypdfium2
    from PIL import ImageDraw

    folder.mkdir(parents=True, exist_ok=True)
    document = pypdfium2.PdfDocument(file)
    for n in sorted({p["page"] for p in pictures} | {t["page"] for t in marked}):
        page = document[n]
        scale = 700 / page.get_height()
        image = page.render(scale=scale).to_pil().convert("RGB")
        pen = ImageDraw.Draw(image)
        for t in (t for t in marked if t["page"] == n):
            for b in t["core"]:
                pen.rectangle([v * scale for v in b], outline="lime" if "optional" not in t else "orange", width=2)
        for p in (p for p in pictures if p["page"] == n):
            pen.rectangle([v * scale for v in p["box"]], outline="red", width=2)
        image.save(folder / f"{file.stem}-{n:03d}.png")
        for i, p in enumerate(p for p in pictures if p["page"] == n and p.get("image")):
            (folder / f"crop-{file.stem}-{n:03d}-{i}.jpg").write_bytes(base64.b64decode(p["image"]))


main()
