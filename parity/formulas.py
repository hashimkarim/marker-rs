"""What PaddleX makes of crops of formulas.

  formulas.py <crops> <layout and reader folder> <official folder or -> <out.json>

For each crop: a sum of the values that the model gets, the LaTeX of the
official weights, and the LaTeX of the smaller model that the port uses, read
one token at a time. PaddleX prepares the image and cleans the text each time.
The official weights are 617 MB; with "-" their answers in <out.json> are kept.
"""
import json
import sys
import zlib
from pathlib import Path

import numpy as np
import onnxruntime
import paddlex
from paddlex.inference.models.formula_recognition import processors
from paddlex.inference.common.reader import ReadImage

crops, small, official, out = sys.argv[1:]
known = json.loads(Path(out).read_text()) if Path(out).exists() else {}
config = json.loads((Path(small) / "PP-FormulaNet_plus-M_inference.json").read_text())
decode = processors.UniMERNetDecode(config["PostProcess"]["character_dict"])
prepare = [processors.UniMERNetImgDecode([384, 384]), processors.UniMERNetTestTransform(), processors.LatexImageFormat()]
if official != "-":
    paddle = paddlex.create_model("PP-FormulaNet_plus-M", model_dir=official, device="cpu", batch_size=1)

options = onnxruntime.SessionOptions()
options.intra_op_num_threads = 4
options.log_severity_level = 3
encoder, decoder = (
    onnxruntime.InferenceSession(f"{small}/{name}.onnx", options, providers=["CPUExecutionProvider"])
    for name in ("encoder", "decoder.draft.k4")
)
numbers = np.load(f"{small}/original_ids.npy")
START, END = (int(np.flatnonzero(numbers == n)[0]) for n in (0, 2))


def read(image):
    cross = dict(zip([o.name for o in encoder.get_outputs()], encoder.run(None, {"encoder/image": image})))
    past = {f"past_{i}_{j}": np.zeros((1, 16, 64, 32), np.float32) for i in range(6) for j in range(2)}
    ids = [START]
    while ids[-1] != END and len(ids) < 2556:
        if len(ids) + 4 > past["past_0_0"].shape[2]:
            past = {name: np.pad(v, ((0, 0), (0, 0), (0, v.shape[2]), (0, 0))) for name, v in past.items()}
        feed = {
            "cursor": np.array([[len(ids) - 1]]),
            "current_token": np.array([[ids[-1]]]),
            "proposals": np.full((1, 4), END),  # never used: only the first answer counts
        }
        *state, best, _ = decoder.run(None, {**cross, **past, **feed})
        past = dict(zip(past, state))
        ids.append(int(best[0, 0]))
    return decode([np.array([numbers[i] for i in ids])])[0] if ids[-1] == END else None


result = {}
for path in sorted(Path(crops).glob("*.png")):
    images = ReadImage(format="RGB")(imgs=[str(path)])
    for step in prepare:
        images = step(images)
    image = np.asarray(images[0], np.float32).reshape(1, 1, 384, 384)
    text = known[path.name]["official"] if official == "-" else next(iter(paddle.predict(str(path))))["rec_formula"]
    result[path.name] = {"input": zlib.crc32(image.tobytes()), "latex": read(image), "official": text}
Path(out).write_text(json.dumps(result, indent=1, ensure_ascii=False))
