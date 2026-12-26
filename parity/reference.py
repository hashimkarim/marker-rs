"""Dump the Python reference's intermediate results, one JSON file per PDF.

  python parity/reference.py <stage> <input-dir> <output-dir>

Run it in the environment described by parity/requirements.lock.
"""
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
    with ProcessPoolExecutor(int(os.environ.get("PARITY_JOBS", "4")), mp_context=get_context("spawn")) as pool:
        for _ in pool.map(run_one, jobs):
            pass


if __name__ == "__main__":
    main()
