# For ops.sh and calls.sh: Python writes random cases with its answers, the
# port repeats them. The groups run at the same time; the cases go through a
# pipe, not the disk. The port ends its report with `PASS <number of cases>`,
# which has to be the number that Python wrote.
groups() { # ops|calls [group ...]
  local kind=$1 status=0 g pids=() log; shift
  [[ $# -gt 0 ]] || set -- $("$PY" -W ignore "$here/$kind.py" --list)
  for g in "$@"; do
    log=$D/tmp/$kind-$g; rm -f "$log".{txt,err}
    nice "$PY" -W ignore "$here/$kind.py" "$g" 2> "$log.err" | "$PROGRAMS/parity" "$kind" > "$log.txt" 2>&1 & pids+=($!)
  done
  for p in "${pids[@]}"; do wait "$p" || status=1; done
  for g in "$@"; do
    log=$D/tmp/$kind-$g
    echo "== $g"; tail -n 25 "$log.txt"
    local cases; cases=$(sed -n 's/^cases: //p' "$log.err")
    if [[ -z $cases || $(tail -n 1 "$log.txt") != "PASS $cases" ]]; then
      echo "FAIL: Python wrote ${cases:-no number of} cases"; status=1
    fi
  done
  verdict $status
}
