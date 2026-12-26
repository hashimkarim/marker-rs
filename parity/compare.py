"""Compare two trees of JSON stage dumps.

  python parity/compare.py <reference-dir> <port-dir> [--tol 0]

Text and structure must be identical. Floats must differ by at most --tol
(absolute; default 0, bit-exact).
"""
import argparse
import json
import math
import os
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


class Diff:
    def __init__(self, tol):
        self.tol, self.values, self.max_delta, self.found = tol, 0, 0.0, []

    def walk(self, a, b, path):
        number = lambda x: isinstance(x, (int, float)) and not isinstance(x, bool)
        if number(a) and number(b):
            self.values += 1
            if a != b:
                delta = abs(a - b)
                if math.isnan(delta) or delta > self.tol:
                    self.found.append((path, a, b))
                else:
                    self.max_delta = max(self.max_delta, delta)
        elif type(a) is not type(b):
            self.found.append((path, a, b))
        elif isinstance(a, dict):
            if a.keys() != b.keys():
                self.found.append((path + ".keys", sorted(a), sorted(b)))
            for k in a.keys() & b.keys():
                self.walk(a[k], b[k], f"{path}.{k}")
        elif isinstance(a, list):
            if len(a) != len(b):
                self.found.append((path + ".len", len(a), len(b)))
            for i, (x, y) in enumerate(zip(a, b)):
                self.walk(x, y, f"{path}[{i}]")
        else:
            self.values += 1
            if a != b:
                self.found.append((path, a, b))


def compare(job):
    reference, port, tol, show = job
    if not port.exists():
        return ["MISSING"], 0, 0.0, 1
    diff = Diff(tol)
    diff.walk(json.loads(reference.read_text()), json.loads(port.read_text()), "")
    lines = [f"DIFF: {len(diff.found)}"] if diff.found else []
    for path, a, b in diff.found[:show]:
        lines.append(f"   {path}\n     python {str(a)[:200]!r}\n     rust   {str(b)[:200]!r}")
    return lines, diff.values, diff.max_delta, bool(diff.found)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("port", type=Path)
    parser.add_argument("--tol", type=float, default=0.0)
    parser.add_argument("--show", type=int, default=3)
    parser.add_argument("--differing", type=Path, help="write the names of the files that differ here")
    args = parser.parse_args()
    files = sorted(p.relative_to(args.reference) for p in args.reference.rglob("*.json"))
    same = values = 0
    worst = 0.0
    differing = []
    jobs = [(args.reference / rel, args.port / rel, args.tol, args.show) for rel in files]
    with ProcessPoolExecutor(int(os.environ.get("PARITY_JOBS", "4"))) as pool:
        for rel, (lines, count, delta, bad) in zip(files, pool.map(compare, jobs)):
            values += count
            worst = max(worst, delta)
            same += not bad
            if bad:
                differing.append(f"{rel}\n")
            if lines:
                print(rel, *lines, sep="\n")
    print(f"{same}/{len(files)} files equal, {values} values, tolerance {args.tol}, largest accepted delta {worst}")
    if args.differing:
        args.differing.write_text("".join(differing))
    return 0 if files and same == len(files) else 1


if __name__ == "__main__":
    sys.exit(main())
