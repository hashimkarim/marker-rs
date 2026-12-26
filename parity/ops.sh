#!/usr/bin/env bash
# parity/ops.sh [group ...]: compare the re-implemented numpy, OpenCV, Pillow
# and text operations with the Python packages on random cases. The groups run
# at the same time; the cases go through a pipe, not the disk.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
here=$(dirname "$0") py=$MARKER_RS_DATA/envs/marker/bin/python
[[ $# -gt 0 ]] || set -- $("$py" "$here/ops.py" --list)
status=0 pids=()
for g in "$@"; do
  (nice "$py" -W ignore "$here/ops.py" "$g" | "$MARKER_RS_DATA/target/release/parity" ops) \
    > "$MARKER_RS_DATA/tmp/ops-$g.txt" 2>&1 & pids+=($!)
done
for p in "${pids[@]}"; do wait "$p" || status=1; done
for g in "$@"; do echo "== $g"; tail -n 25 "$MARKER_RS_DATA/tmp/ops-$g.txt"; done
exit $status
