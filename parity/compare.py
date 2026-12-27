"""Compare two trees of JSON stage dumps.

  python parity/compare.py --corpus <folder> <reference-dir> <port-dir>

Everything must be the same: the files, one for each file of the corpus, the
order of the keys, the kind of each number (0 is not 0.0) and its bits (0.0 is
not -0.0).
"""
import argparse
import json
import os
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


class Diff:
    def __init__(self):
        self.values, self.found = 0, []

    def walk(self, a, b, path):
        if type(a) is not type(b):
            self.found.append((path, a, b))
        elif isinstance(a, dict):
            if list(a) != list(b):
                kind = ".keys" if a.keys() != b.keys() else ".order of keys"
                self.found.append((path + kind, list(a), list(b)))
            for k in a:
                if k in b:
                    self.walk(a[k], b[k], f"{path}.{k}")
        elif isinstance(a, list):
            if len(a) != len(b):
                self.found.append((path + ".len", len(a), len(b)))
            for i, (x, y) in enumerate(zip(a, b)):
                self.walk(x, y, f"{path}[{i}]")
        else:
            self.values += 1
            if repr(a) != repr(b):  # for floats: the same bits, or both nan
                self.found.append((path, a, b))


def compare(job):
    reference, port, show, any_error = job
    ours, theirs = json.loads(reference.read_text()), json.loads(port.read_text())
    if any_error and all(isinstance(side, dict) and list(side) == ["error"] for side in (ours, theirs)):
        return [], 1, True
    diff = Diff()
    diff.walk(ours, theirs, "")
    lines = [f"DIFF: {len(diff.found)}"] if diff.found else []
    for path, a, b in diff.found[:show]:
        lines.append(f"   {path}\n     python {str(a)[:200]!r}\n     rust   {str(b)[:200]!r}")
    return lines, diff.values, isinstance(ours, dict) and list(ours) == ["error"]


def results(folder):
    return {str(p.relative_to(folder)) for p in folder.rglob("*") if p.is_file()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("port", type=Path)
    parser.add_argument("--corpus", type=Path, required=True, help="the files that both sides were given")
    parser.add_argument("--show", type=int, default=3)
    parser.add_argument("--differing", type=Path, help="write the names of the files that differ here, if nothing else is wrong")
    parser.add_argument("--known", type=Path, help="files that must differ, each with its reason: `name: reason`")
    parser.add_argument("--any-error", action="store_true", help="where both fail, their words may differ")
    args = parser.parse_args()
    known = {}
    if args.known:
        known = dict(line.split(": ", 1) for line in args.known.read_text().splitlines() if ": " in line)
    wanted = {str(p.relative_to(args.corpus)).removesuffix(".pdf") + ".json" for p in args.corpus.rglob("*") if p.is_file()}
    reference, port = results(args.reference), results(args.port)
    failed = not wanted
    for names, what in (
        (wanted - reference, "no result of Python"),
        (reference - wanted, "a result of Python for a file that is not in the corpus"),
        (wanted - port, "no result of the port"),
        (port - wanted, "an extra file of the port"),
        (known.keys() - wanted, "listed as known, but not in the corpus"),
    ):
        for name in sorted(names)[:10]:
            print(f"{name}: {what}")
        if names:
            print(f"{len(names)} in all: {what}")
            failed = True
    files = sorted(wanted & reference & port)
    same = values = errors = 0
    differing = []
    jobs = [(args.reference / rel, args.port / rel, args.show, args.any_error) for rel in files]
    with ProcessPoolExecutor(int(os.environ.get("COMPARE_JOBS", "4"))) as pool:
        for rel, (lines, count, error) in zip(files, pool.map(compare, jobs, chunksize=4)):
            values += count
            if rel in known:
                if not lines:
                    print(f"{rel}: equal, but listed as known to differ")
                    failed = True
                continue
            if lines:
                differing.append(f"{rel}\n")
                print(rel, *lines, sep="\n")
            else:
                same += 1
                errors += error
    if known:
        print(f"{len(known)} files are known to differ, for the reasons in {args.known}")
    print(f"{same}/{len(wanted - known.keys())} files equal, {values} values"
          + (f"; in {errors} of them both fail{'' if args.any_error else ' with the same message'}" if errors else ""))
    if args.differing and not failed:
        args.differing.write_text("".join(differing))
    return 1 if failed or differing else 0


if __name__ == "__main__":
    sys.exit(main())
