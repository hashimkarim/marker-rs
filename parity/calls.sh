#!/usr/bin/env bash
# parity/calls.sh [group ...]: compare Marker's string functions with Python on
# random arguments.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
here=$(dirname "$0") py=$MARKER_RS_DATA/envs/marker/bin/python
[[ $# -gt 0 ]] || set -- $("$py" -W ignore "$here/calls.py" --list)
status=0 pids=()
for g in "$@"; do
  (nice "$py" -W ignore "$here/calls.py" "$g" 2>/dev/null | "$MARKER_RS_DATA/target/release/parity" calls) \
    > "$MARKER_RS_DATA/tmp/calls-$g.txt" 2>&1 & pids+=($!)
done
for p in "${pids[@]}"; do wait "$p" || status=1; done
for g in "$@"; do echo "== $g"; tail -n 25 "$MARKER_RS_DATA/tmp/calls-$g.txt"; done
exit $status
