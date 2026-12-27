"""parity/memory.py [--find] [name ...]: does the port need less memory than Python?

For each file of parity/make_large.py and mode, finds the lowest memory limit
(a control group without swap) under which Python converts the file, and keeps
it in $MARKER_RS_DATA/ref/memory.json. Under that limit the port has to convert
the file, too. --find also finds the lowest limit of the port. Limits are
found to within 4%.
"""
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DATA = Path(os.environ["MARKER_RS_DATA"])
PORT = Path(os.environ.get("PARITY_PROGRAMS", DATA / "target/release")) / "marker_single"
PYTHON = DATA / "envs/marker/bin/marker_single"
KEPT = DATA / "ref/memory.json"
FOLDER = DATA / "bench/large"
WORK = Path(os.environ["TMPDIR"], "memory")
FAST = ("a0-rgb.tif", "a0-fax.tif", "108mp.jpg", "page-5000pt.pdf")
MOST = 9000


def converts(program, file, mode, limit):
    """Whether a program converts a file with so many megabytes."""
    out = WORK / f"{program.parent.name}-{file.name}-{mode}"
    shutil.rmtree(out, ignore_errors=True)
    scope = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={limit}M", "-p", "MemorySwapMax=0"]
    command = [*scope, "nice", program, file, "--mode", mode, "--output_dir", out]
    env = {**os.environ, "HOME": str(DATA / "home"), "TORCH_DEVICE": "cpu"}
    try:
        ran = subprocess.run(command, capture_output=True, text=True, env=env, timeout=600)
    except subprocess.TimeoutExpired:
        return False, "takes too long"
    done = ran.returncode == 0 and any(out.rglob("*.md"))
    shutil.rmtree(out, ignore_errors=True)
    return done, (ran.stderr.strip().splitlines() or [f"exit code {ran.returncode}"])[-1][-200:]


def lowest(program, file, mode, low, high):
    if not converts(program, file, mode, high)[0]:
        return None
    while high > low * 1.04 + 1:
        middle = int((low * high) ** 0.5)
        if converts(program, file, mode, middle)[0]:
            high = middle
        else:
            low = middle
    return high


def main():
    names = [a for a in sys.argv[1:] if not a.startswith("--")]
    if not FOLDER.is_dir():
        subprocess.run([DATA / "envs/marker/bin/python", Path(__file__).parent / "make_large.py", FOLDER], check=True)
    kept = json.loads(KEPT.read_text()) if KEPT.exists() else {}
    files = sorted(FOLDER.iterdir())
    cases = [(f, "no_ocr") for f in files] + [(f, "fast") for f in files if f.name in FAST]
    cases = [(f, m) for f, m in cases if not names or f.name in names]

    def case(item):
        file, mode = item
        name = f"{file.name} {mode}"
        if name not in kept:
            kept[name] = lowest(PYTHON, file, mode, 250, MOST)
            KEPT.write_text(json.dumps(dict(kept), indent=1, sort_keys=True))
        if kept[name] is None:
            return False, f"FAIL {name}: Python does not convert it"
        done, why = converts(PORT, file, mode, kept[name])
        line = f"{'ok  ' if done else 'FAIL'} {name}: Python needs {kept[name]} MB"
        if "--find" in sys.argv:
            line += f", the port {lowest(PORT, file, mode, 50, MOST)} MB"
        return done, line if done else f"{line}; with that the port says: {why}"

    failed = 0
    with ThreadPoolExecutor(int(os.environ.get("LANES", 3))) as pool:
        for done, line in pool.map(case, cases):
            print(line, flush=True)
            failed += not done
    print("FAIL" if failed or not cases else "PASS")
    sys.exit(bool(failed or not cases))


main()
