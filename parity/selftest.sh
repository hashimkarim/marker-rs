#!/usr/bin/env bash
# parity/selftest.sh [script ...]: does every comparison notice when the port
# is wrong? Runs each script with the real port, which must pass, and then with
# a port that crashes, does nothing, or has one small fault, which must fail.
# Corpora are small; the first run makes Python's side.
source "$(dirname "$0")/common.sh"
ulimit -c 0
export REAL=$PROGRAMS ALONE_MAX=0 PARITY_JOBS=2
work=$D/tmp/selftest; rm -rf "$work"; mkdir -p "$work/bin" "$work/empty"
for program in parity marker marker_single marker_server marker_gui; do
  printf '#!/bin/sh\nexec python3 "%s/stand_ins/broken.py" %s "$@"\n' "$here" "$program" > "$work/bin/$program"
  chmod +x "$work/bin/$program"
done
small=$D/bench/selftest
if [[ ! -d $small ]]; then
  mkdir -p "$small"
  cp -L $(ls "$D"/bench/office-sample/*.docx | head -4) "$small"
fi
pdf=$(ls "$D"/bench/sub10/*.pdf | head -1)

declare -A commands=(
  [stage]="$here/stage.sh no_ocr sub10"
  [files]="$here/files.sh $small html layout"
  [fonts]="$here/fonts.sh $small"
  [images]="$here/images.sh images"
  [ops]="$here/ops.sh numeric ink"
  [formulas]="$here/formulas.sh"
  [calls]="$here/calls.sh blocks command"
  [surya]="env CORPORA=sub10 $here/surya.sh vllm made-up"
  [llm]="env CORPORA=sub10 $here/llm.sh gemini fast"
  [commands]="$here/commands.sh html json"
  [server]="$here/server.sh"
  [backends]="$PY $here/backends.py docker"
  [cost]="$PY $here/cost.py 1 0-3 no_ocr -- $pdf"
  [figures]="$PY $here/figures.py $here/figures/documents.json $D/bench/docs-small --mode no_ocr"
  [exits]="env ROUNDS=1 $here/exits.sh"
  [score]="$here/score.sh selftest $work/empty"
  [memory]="$PY $here/memory.py"
  [heavy]="$here/heavy.sh"
)
declare -A faults=(
  [stage]="none crash silent late kind sign bit text order extra missing"
  [files]="none crash silent late bit text order extra missing"
  [fonts]="none crash silent late glyph extra missing"
  [images]="none crash silent late kind order extra missing"
  [ops]="none crash silent late bit missing"
  [formulas]="none crash silent late text extra missing"
  [calls]="none crash silent late kind text order missing"
  [surya]="none crash silent late kind bit text order extra missing"
  [llm]="none crash silent late kind bit text order extra missing"
  [commands]="none crash silent late kind bit text order extra missing"
  [server]="none crash silent kind bit text order"
  [backends]="none crash silent late kind bit text order extra missing"
  [cost]="none crash silent late missing"
  [figures]="none crash silent late missing"
  [exits]="none crash silent"
  [score]="missing"  # there is no result for any page
  [memory]="none crash silent"
  [heavy]="none crash silent"
)
one() { # script
  local bad=0 fault expected got
  for fault in ${faults[$1]}; do
    export FAULT=$fault APPLIED=$work/applied-$1-$fault
    PARITY_PROGRAMS=$work/bin ${commands[$1]} > "$work/$1-$fault.txt" 2>&1 && got=pass || got=fail
    [[ $fault == none ]] && expected=pass || expected=fail
    [[ $fault == none || $1 == score || -e $APPLIED ]] || got="nothing: the fault was not applied"
    [[ $got == "$expected" ]] && continue
    echo "$1 with fault \"$fault\": expected $expected, got $got (see $work/$1-$fault.txt)"; bad=1
  done
  (( bad )) || echo "$1: passes as it is, fails with $(wc -w <<< "${faults[$1]/none/}") faults"
  return $bad
}
[[ $# -gt 0 ]] || set -- "${!commands[@]}"
status=0 pids=()
for script in "$@"; do
  while (( $(jobs -rp | wc -l) >= 5 )); do wait -n || status=1; done
  one "$script" & pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid" || status=1; done
verdict $status
