"""Dump the Python reference's intermediate results, one JSON file per PDF.

  python parity/reference.py <stage> <input-dir> <output-dir>

Run it in the environment described by parity/requirements.lock.
"""
import functools
import json
import os
import sys
from concurrent.futures import ProcessPoolExecutor
from dataclasses import asdict
from multiprocessing import get_context
from pathlib import Path

STAGES = {}


def stage(fn):
    STAGES[fn.__name__] = fn
    return fn


@stage
def pdftext(path):
    from pdftext.extraction import dictionary_output, plain_text_output
    from pdftext.tables import table_cell_text

    pages = dictionary_output(str(path), keep_chars=True, flatten_pdf=True, quote_loosebox=False)
    tables = []
    for page in pages:
        w, h = page["width"], page["height"]
        areas = [[0, 0, w * 2, h * 2], [0, h * 0.5, w, h * 1.5]]
        tables.append(table_cell_text(areas, page, [w * 2, h * 2]))
    for page in pages:
        page["refs"] = [asdict(r) for r in page["refs"]]
    return {"pages": pages, "tables": tables, "plain": plain_text_output(str(path), sort=True)}


@functools.cache
def engine():
    from marker.ocr.indra import IndraRecognitionPredictor

    return IndraRecognitionPredictor(threads=4).engine


OCR_PAGES = 12  # of each document, also read without the text layer


@stage
def indra(path):
    """Detection and recognition alone, then whole pages with and without the
    text layer."""
    import numpy as np
    import pypdfium2 as pdfium
    from indra_ocr import Converter
    from indra_ocr.document import _render

    ocr = engine()
    ocr.table_heads = False
    doc = pdfium.PdfDocument(str(path))
    auto, always = (Converter(ocr, dpi=192.0, mode=m, image_ocr=True) for m in ("auto", "ocr"))

    def page_of(conv, i):
        p = conv._safe(lambda: conv.pdf_page(str(path), doc, i))
        return {
            "source": p.source, "note": p.note, "rotation": p.rotation, "skew": p.skew, "vertical": p.vertical,
            "lines": [{"box": list(ln.box), "text": ln.text, "conf": ln.conf} for ln in p.lines],
            "blocks": p.blocks, "markdown": p.markdown,
        }

    pages = []
    for i in range(len(doc)):
        out = {"auto": page_of(auto, i)}
        if i < OCR_PAGES:
            gray = _render(doc[i], auto.page_scale(doc[i]))
            boxes = ocr.detect(gray)
            read = ocr.recognize(gray, boxes)
            out["detect"] = np.asarray(boxes, np.float32).tolist()
            out["recognize"] = [[text, float(conf)] for text, conf, _ in read]
            out["ocr"] = page_of(always, i)
        pages.append(out)
    return pages


def image_sum(image):
    import zlib

    return [*image.size, zlib.crc32(image.convert("RGB").tobytes())]


def spans_of(line):
    return [
        {
            "polygon": s.polygon.polygon, "text": s.text, "font": s.font, "weight": s.font_weight,
            "size": s.font_size, "from": s.minimum_position, "to": s.maximum_position,
            "formats": sorted(s.formats), "url": s.url, "sup": s.has_superscript, "sub": s.has_subscript,
        }
        for s in line.spans
    ]


@stage
def provider(path):
    from marker.providers.pdf import PdfProvider

    p = PdfProvider(str(path), {"keep_chars": True})
    strict = PdfProvider(str(path), {"force_ocr": True})
    ids = list(p.page_range)
    pages = []
    for i, low, high in zip(ids, p.get_images(ids, 96), p.get_images(ids, 192)):
        lines = p.page_lines.get(i, [])
        pages.append({
            "bbox": p.get_page_bbox(i).polygon,
            "ocr_bbox": strict.get_page_bbox(i).polygon,
            "lines": [{"polygon": ln.line.polygon.polygon, "spans": spans_of(ln)} for ln in lines],
            "chars": [[[[c.text, c.idx, c.polygon.polygon] for c in s] for s in ln.chars] for ln in lines],
            "refs": [asdict(r) for r in p.get_page_refs(i)],
            "images": [image_sum(low), image_sum(high)],
        })
    return pages


def run_one(job):
    name, pdf, out = job
    out.parent.mkdir(parents=True, exist_ok=True)
    try:
        value = STAGES[name](pdf)
    except Exception as e:
        value = {"error": f"{e}"}
    out.write_text(json.dumps(value, ensure_ascii=False, default=lambda o: o.tolist()))


def main():
    name, source, dest = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    jobs = [(name, pdf, (dest / pdf.relative_to(source)).with_suffix(".json")) for pdf in source.rglob("*.pdf")]
    jobs.sort(key=lambda job: -job[1].stat().st_size)  # long documents first
    # PDFium's answers can depend on the documents a process opened before
    alone = 1 if os.environ.get("PARITY_ALONE") else None
    with ProcessPoolExecutor(
        int(os.environ.get("PARITY_JOBS", "4")), mp_context=get_context("spawn"), max_tasks_per_child=alone
    ) as pool:
        for _ in pool.map(run_one, jobs):
            pass


if __name__ == "__main__":
    main()
