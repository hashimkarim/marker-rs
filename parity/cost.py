"""parity/cost.py [--figures | --formulas] <rounds> <cores> <mode>... -- <file or folder>...

Wall time, CPU time and peak memory of Marker and of the port on the same
files and cores, in runs that take turns. A folder goes through `marker`, a
file through `marker_single`, both as a user would call them. Memory is the
sum over all processes of a run (PSS), sampled ten times a second.
With --figures or --formulas, compares the port with itself: without and with
--extract_figures or --read_formulas.
"""

import os
import shutil
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

DATA = Path(os.environ["MARKER_RS_DATA"])
PROGRAMS = Path(os.environ.get("PARITY_PROGRAMS", DATA / "target/release"))
SIDES = {"Python": DATA / "envs/marker/bin", "Rust": PROGRAMS}
ADDED = {"--figures": "--extract_figures", "--formulas": "--read_formulas"}
added = ADDED.get(sys.argv[1]) if len(sys.argv) > 1 else None
if added:
    del sys.argv[1]
    SIDES = {"off": PROGRAMS, "on": PROGRAMS}


def pss(root: int) -> int:
    """Memory of a process and all below it, in bytes."""
    total, left = 0, [root]
    while left:
        pid = left.pop()
        try:
            with open(f"/proc/{pid}/smaps_rollup") as f:
                total += sum(int(line.split()[1]) for line in f if line.startswith("Pss:"))
            for task in os.listdir(f"/proc/{pid}/task"):
                with open(f"/proc/{pid}/task/{task}/children") as f:
                    left += map(int, f.read().split())
        except OSError:
            pass
    return total * 1024


def run(side: str, mode: str, path: Path, cores: str) -> tuple[float, float, float]:
    out = DATA / "tmp/cost-out"
    shutil.rmtree(out, ignore_errors=True)
    program = SIDES[side] / ("marker" if path.is_dir() else "marker_single")
    command = ["taskset", "-c", cores, program, path, "--mode", mode, "--output_dir", out]
    command += [added] * (side == "on")
    env = {**os.environ, "HOME": str(DATA / "home")}
    begin = time.monotonic()
    process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
    peak = 0
    done = threading.Event()

    def watch() -> None:
        nonlocal peak
        while not done.wait(0.1):
            peak = max(peak, pss(process.pid))

    watcher = threading.Thread(target=watch)
    watcher.start()
    _, status, usage = os.wait4(process.pid, 0)
    wall = time.monotonic() - begin
    process.returncode = status
    done.set()
    watcher.join()
    if status:
        sys.exit(f"{side} {mode} {path}: status {status}")
    written = len(list(out.rglob("*.md")))
    wanted = len(list(path.iterdir())) if path.is_dir() else 1
    if written != wanted:
        sys.exit(f"{side} {mode} {path}: {written} of {wanted} files converted")
    return wall, usage.ru_utime + usage.ru_stime, peak / 1e6


def main() -> None:
    split = sys.argv.index("--")
    rounds, cores, modes = int(sys.argv[1]), sys.argv[2], sys.argv[3:split]
    print(f"cores {cores}, {rounds} rounds: median wall s / CPU s / peak MB, and the range of the wall time")
    for mode in modes:
        for path in map(Path, sys.argv[split + 1 :]):
            runs = {side: [] for side in SIDES}
            for _ in range(rounds):
                for side in SIDES:
                    runs[side].append(run(side, mode, path, cores))
            for side, all_runs in runs.items():
                wall, cpu, peak = (statistics.median(r[i] for r in all_runs) for i in range(3))
                low, high = min(r[0] for r in all_runs), max(r[0] for r in all_runs)
                print(f"{mode:7} {path.name:24} {side:6} {wall:7.2f} {cpu:7.1f} {peak:6.0f}   {low:.2f}-{high:.2f}", flush=True)


main()
