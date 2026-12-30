#!/usr/bin/env bash
# parity/formulas.sh: the reader of --read_formulas against PaddleX 3.8 on the
# formulas of formulas.json: a PDF of $MARKER_RS_DATA/bench, a page and a box in
# pixels at 192 dpi, from pages of olmOCR-Bench and papers. For every crop the values
# that the model gets have to be PaddleX's to the last bit, and so has the
# LaTeX, which PaddleX's own code makes from the same model. The port's model is
# a smaller form of the official one: the crops that this one reads otherwise
# are in formulas.known, and no other may differ.
#
# REF=1 makes Python's side again; it needs PaddleX in PADDLEX_PYTHON,
# tokenizers 0.22.2 and onnxruntime 1.23.2 in $MARKER_RS_DATA/envs/formulas, and
# in PADDLEX_MODEL the folder of PaddlePaddle/PP-FormulaNet_plus-M at 712e6e2e,
# without which the answers of the official model are kept.
source "$(dirname "$0")/common.sh"
crops=$D/bench/formulas python=$STAGES/formulas/python.json out=$STAGES/formulas/rs
small=$XDG_CACHE_HOME/marker_formulas/c1c1ce8617bb98df6bf67a2b3ee09bed8bfa16dc/reader
[[ -d $crops ]] || "$PY" - "$here/formulas.json" "$crops" <<'E' || verdict 1
import json, sys
from pathlib import Path
import pypdfium2
rows, crops = json.loads(Path(sys.argv[1]).read_text()), Path(sys.argv[2])
crops.mkdir()
for n, (pdf, page, x0, y0, x1, y1) in enumerate(rows):
    image = pypdfium2.PdfDocument(crops.parent / pdf)[page].render(scale=192 / 72, grayscale=True).to_pil().convert("L")
    box = max(0, x0 - 2), max(0, y0 - 2), min(image.width, x1 + 3), min(image.height, y1 + 3)
    image.crop(box).save(crops / f"{n:03}.png")
E
if [[ ${REF:-0} == 1 || ! -f $python ]]; then
  PYTHONPATH=$D/envs/formulas nice "${PADDLEX_PYTHON:?}" -W ignore "$here/formulas.py" "$crops" "$small" "${PADDLEX_MODEL:--}" "$python" ||
    verdict 1
fi
port formulas "$crops" "$out" || verdict 1
python3 - "$python" "$out" "$here/formulas.known" "$crops" <<'E'
import json, sys
from pathlib import Path
python, out, known, crops = sys.argv[1:]
python = json.loads(Path(python).read_text())
port = {p.name.removesuffix(".json"): json.loads(p.read_text()) for p in Path(out).iterdir()}
names = {p.name for p in Path(crops).glob("*.png")}
known = {line.split()[0] for line in Path(known).read_text().splitlines() if line and line[0] != "#"}
bad = [f"{n}: only on one side" for n in sorted(names ^ set(python) | names ^ set(port))]
for name in sorted(set(python) & set(port)):
    a, b = python[name], port[name]
    if a["input"] != b.get("input"):
        bad.append(f"{name}: the model gets other values")
    if a["latex"] != b.get("latex"):
        bad.append(f"{name}: Python {a['latex']}\n{' ' * len(name)}  port {b.get('latex', b)}")
    if (a["official"] == b.get("latex")) == (name in known):
        what = "is equal now" if name in known else "differs from the official model:"
        bad.append(f"{name} {what}\n  {a['official']}\n  {b.get('latex')}")
print("\n".join(bad[:40]))
print(f"{len(names)} crops, {len(known)} of them known to differ from the official model, {len(bad)} faults")
sys.exit(bool(bad) or not names)
E
verdict $?
