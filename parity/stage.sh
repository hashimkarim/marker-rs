#!/usr/bin/env bash
# parity/stage.sh <stage> [--tol X]: dump one stage from the port on both
# corpora and compare it with Python. REF=1 regenerates the Python side.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA stage=$1; shift
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
# Indra uses 4 threads for each document
[[ $stage == pdftext ]] || export PARITY_JOBS=${PARITY_JOBS:-1}
one() { # corpus-name corpus-dir
  local ref=$D/stages/ref/$stage/$1 port=$D/stages/rs/$stage/$1
  if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
    nice "$D/envs/marker/bin/python" "$(dirname "$0")/reference.py" "$stage" "$2" "$ref"
  fi
  nice "$D/target/release/parity" "$stage" "$2" "$port"
  echo "== $stage $1"
  python3 "$(dirname "$0")/compare.py" "$ref" "$port" "${@:3}"
}
one docs "$D/bench/docs" "$@" > "$D/tmp/$stage-docs.txt" 2>&1 &
one olmocr "$D/bench/olmocr/pdfs" "$@" > "$D/tmp/$stage-olmocr.txt" 2>&1 &
wait
tail -n "${LINES_SHOWN:-40}" "$D/tmp/$stage-docs.txt" "$D/tmp/$stage-olmocr.txt"
