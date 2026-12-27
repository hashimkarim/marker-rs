#!/usr/bin/env bash
# parity/files.sh <corpus-dir> <stage> ...: dump stages from the port for a
# folder of files of any format and compare them with Python. REF=1
# regenerates the Python side. KNOWN names a list of files that must differ.
source "$(dirname "$0")/common.sh"
corpus=${1%/} name=$(corpus_name "$1") status=0; shift
export PARITY_JOBS=${PARITY_JOBS:-2}
for stage in "$@"; do
  echo "== $stage $name"
  check "$stage" "$corpus" "$STAGES/ref/$stage/$name" "$STAGES/rs/$stage/$name" ${KNOWN:+--known "$KNOWN"} \
    2> "$D/tmp/$stage-$name.log" || status=1
done
verdict $status
