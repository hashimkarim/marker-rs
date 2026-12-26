#!/usr/bin/env bash
# parity/stage.sh <stage> [--tol X]: dump one stage from the port on both
# corpora and compare it with Python. REF=1 regenerates the Python side.
# PDFium's answers can depend on the documents a process opened before, so
# documents that differ are repeated on both sides in processes of their own.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA stage=$1 here=$(dirname "$0"); shift
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
# Indra uses 4 threads for each document
[[ $stage == pdftext || $stage == provider ]] || export PARITY_JOBS=${PARITY_JOBS:-1}
one() { # corpus-name corpus-dir
  local ref=$D/stages/ref/$stage/$1 port=$D/stages/rs/$stage/$1 list=$D/tmp/$stage-$1.differing
  if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
    nice "$D/envs/marker/bin/python" "$here/reference.py" "$stage" "$2" "$ref"
  fi
  nice "$D/target/release/parity" "$stage" "$2" "$port"
  echo "== $stage $1"
  python3 "$here/compare.py" "$ref" "$port" --differing "$list" "${@:3}"
  local count; count=$(wc -l < "$list")
  (( count > 0 && count <= ${ALONE_MAX:-20} )) || return
  local alone=$D/stages/alone/$stage/$1 name
  rm -rf "$alone"; mkdir -p "$alone"
  while read -r name; do
    mkdir -p "$alone/in/$(dirname "$name")"
    ln -s "$2/${name%.json}.pdf" "$alone/in/${name%.json}.pdf"
  done < "$list"
  export PARITY_ALONE=1
  nice "$D/envs/marker/bin/python" "$here/reference.py" "$stage" "$alone/in" "$alone/ref"
  nice "$D/target/release/parity" "$stage" "$alone/in" "$alone/rs"
  echo "== those $count in processes of their own"
  python3 "$here/compare.py" "$alone/ref" "$alone/rs" "${@:3}"
}
one docs "$D/bench/docs" "$@" > "$D/tmp/$stage-docs.txt" 2>&1 &
one olmocr "$D/bench/olmocr/pdfs" "$@" > "$D/tmp/$stage-olmocr.txt" 2>&1 &
wait
tail -n "${LINES_SHOWN:-40}" "$D/tmp/$stage-docs.txt" "$D/tmp/$stage-olmocr.txt"
