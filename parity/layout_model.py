"""parity/layout_model.py <model.onnx> <size> <folder> <out.json> [--threads 4]

What a layout model would find instead of the rules of --extract_figures: runs
PP-DocLayout on every page of the PDFs and writes its images and charts with
their scores, for `parity/figures.py --found <out.json> --least <score>`.
Only an evaluation; the port does not have this model. docs/PORT.md says how
the ONNX files are made.
"""

import argparse
import json
import resource
import time
from pathlib import Path

import cv2
import numpy as np
import onnxruntime
import pypdfium2

IMAGE, CHART = 1, 18
MEAN, STD = np.array([0.485, 0.456, 0.406], np.float32), np.array([0.229, 0.224, 0.225], np.float32)

parser = argparse.ArgumentParser()
parser.add_argument("model")
parser.add_argument("size", type=int)
parser.add_argument("folder", type=Path)
parser.add_argument("out", type=Path)
parser.add_argument("--threads", type=int, default=4)
args = parser.parse_args()

options = onnxruntime.SessionOptions()
options.log_severity_level = 3
options.intra_op_num_threads = args.threads
started = time.perf_counter()
base = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
session = onnxruntime.InferenceSession(args.model, options, providers=["CPUExecutionProvider"])
loaded = time.perf_counter() - started
found, times = {}, []
for file in sorted(args.folder.glob("*.pdf")):
    found[file.name] = []
    document = pypdfium2.PdfDocument(file)
    for n in range(len(document)):
        page = document[n]
        image = page.render(scale=2).to_numpy()
        image = cv2.cvtColor(image, cv2.COLOR_GRAY2RGB if image.ndim == 2 or image.shape[2] == 1 else cv2.COLOR_BGR2RGB)
        h, w = image.shape[:2]
        started = time.perf_counter()
        small = cv2.resize(image, (args.size, args.size), interpolation=cv2.INTER_CUBIC)
        pixels = ((small.astype(np.float32) / 255 - MEAN) / STD).transpose(2, 0, 1)[None]
        scale = np.array([[args.size / h, args.size / w]], np.float32)
        boxes = session.run(None, {"image": pixels, "scale_factor": scale})[0]
        times.append(time.perf_counter() - started)
        kept = []
        # Of boxes that lie in each other the larger stays, as PaddleX can do.
        for b in sorted(boxes.tolist(), key=lambda b: -(b[4] - b[2]) * (b[5] - b[3])):
            if int(b[0]) in (IMAGE, CHART):
                kept.append({"page": n, "score": b[1], "box": [b[2] / 2, b[3] / 2, b[4] / 2, b[5] / 2]})
        found[file.name] += kept
args.out.write_text(json.dumps(found))
peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
print(f"{len(times)} pages, load {loaded * 1000:.0f} ms, median {np.median(times) * 1000:.0f} ms a page, {args.threads} threads, peak {peak // 1024} MB, {base // 1024} MB before the model")
