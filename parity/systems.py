#!/usr/bin/env python3
"""parity/systems.py <reference> <other> [<name of the other>]

Compares the outputs that tools/check_package.sh made on two systems, and
prints a table for people. Text, structure, pictures and numbers have to be the
same; what may differ is in parity/systems.known, by system, file and page, with
the largest difference of numbers that is allowed there. Exit code 1 if anything
else differs."""
import base64
import difflib
import hashlib
import json
import re
import sys
from pathlib import Path

KNOWN = Path(__file__).parent / "systems.known"


def known(system):
    """`system file kinds number pages`, where `number` is the most that one may
    differ, and `pages` is `-` where the file does not tell pages apart."""
    out = {}
    for line in KNOWN.read_text().splitlines() if KNOWN.exists() else []:
        if line and not line.startswith("#"):
            name, file, kinds, number, pages = line.split()
            if name == system:
                out[file] = set(kinds.split(",")), float(number), None if pages == "-" else set(pages.split(","))
    return out


def walk(a, b, place, found):
    # The name of the PDF that is made of an Office file is random in each run.
    if place == ".debug_data_path" and all(str(v).startswith("debug_data/.tmp") for v in (a, b)):
        return
    if isinstance(a, dict) and isinstance(b, dict):
        if list(a) != list(b):
            found.append(("structure", place, f"{list(a)} / {list(b)}", 0))
        for key in a:
            if key in b:
                walk(a[key], b[key], f"{place}.{key}", found)
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            found.append(("structure", place, f"{len(a)} / {len(b)} entries", 0))
        for i, (x, y) in enumerate(zip(a, b)):
            walk(x, y, f"{place}[{i}]", found)
    elif isinstance(a, (int, float)) and isinstance(b, (int, float)) and type(a) is type(b) and type(a) is not bool:
        if repr(a) != repr(b):
            found.append(("number", place, f"{a!r} / {b!r}", abs(a - b)))
    elif a != b or type(a) is not type(b):
        kind = "picture" if ".images." in place else "text"
        if kind == "picture":
            a, b = (hashlib.sha256(base64.b64decode(v)).hexdigest()[:12] for v in (a, b))
        found.append((kind, place, f"{str(a)[:150]!r} / {str(b)[:150]!r}", 0))


def compare(a, b):
    found = []
    if a.suffix == ".json":
        walk(json.loads(a.read_bytes()), json.loads(b.read_bytes()), "", found)
        # Without that name.
        a, b = (re.sub(rb"debug_data/\.tmp\w+", b"", p.read_bytes()) for p in (a, b))
        if not found and a != b:
            found.append(("bytes", "", "the same JSON in other bytes", 0))
    elif a.read_bytes() != b.read_bytes():
        if a.suffix == ".md":
            lines = (p.read_bytes().decode().splitlines(keepends=True) for p in (a, b))
            changed = [d for d in difflib.unified_diff(*lines, n=0) if d[:3] not in ("---", "+++") and d[0] in "+-"]
            found.append(("text", "", "".join(changed)[:2000], 0))
        else:
            found.append(("picture", "", "other bytes", 0))
    return found


reference, other = Path(sys.argv[1]), Path(sys.argv[2])
allowed = known(sys.argv[3] if len(sys.argv) > 3 else other.name)
files = {p.relative_to(reference).as_posix() for p in reference.rglob("*") if p.is_file()}
others = {p.relative_to(other).as_posix() for p in other.rglob("*") if p.is_file()}
bad, equal, details = [], 0, []
print("| File | Differences | Largest of a number |\n| --- | --- | --- |")
for name in sorted(files | others):
    if name not in files or name not in others:
        bad.append(name)
        print(f"| {name} | only on one side | |")
        continue
    found = compare(reference / name, other / name)
    if not found:
        equal += 1
        continue
    kinds = {kind for kind, *_ in found}
    largest = max(size for *_, size in found)
    may, most, may_pages = allowed.get(name, (set(), 0, None))
    pages = {(re.match(r"\.children\[(\d+)\]", place) or [None, "?"])[1] for _, place, *_ in found}
    is_known = kinds <= may and largest <= most and (may_pages is None or pages <= may_pages)
    if not is_known:
        bad.append(name)
    counts = ", ".join(f"{sum(f[0] == kind for f in found)} {kind}" for kind in sorted(kinds))
    print(f"| {name} | {counts}{' (known)' if is_known else ''} | {largest:.3g} |")
    details += [f"{name}: {kind} {place}: {what}" for kind, place, what, _ in found[:12]]
print(f"\n{equal} of {len(files | others)} files are the same, byte for byte but for random names; {len(bad)} differ in a way that is not known.")
print("\n".join(details), file=sys.stderr)
sys.exit(bool(bad) or not files)
