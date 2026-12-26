#!/usr/bin/env bash
# parity/files.sh <corpus-dir> <stage> ...: dump stages from the port for a
# folder of files of any format and compare them with Python. REF=1
# regenerates the Python side.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
source "$(dirname "$0")/alone.sh"
D=$MARKER_RS_DATA here=$(dirname "$0") corpus=${1%/} name=$(basename "$1") status=0; shift
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
export PARITY_JOBS=${PARITY_JOBS:-2}
for stage in "$@"; do
  ref=$D/stages/ref/$stage/$name port=$D/stages/rs/$stage/$name list=$D/tmp/$stage-$name.differing
  if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
    nice "$D/envs/marker/bin/python" -W ignore "$here/reference.py" "$stage" "$corpus" "$ref" 2> "$D/tmp/$stage-$name.log"
  fi
  rm -rf "$port"
  nice "$D/target/release/parity" "$stage" "$corpus" "$port" 2>&1 | tail -20
  echo "== $stage $name"
  python3 "$here/compare.py" "$ref" "$port" --differing "$list" ${KNOWN:+--known "$KNOWN"} || status=1
  repeat_alone "$stage" "$corpus" "$list" "$D/stages/alone/$stage/$name" 2> /dev/null
done
exit $status
