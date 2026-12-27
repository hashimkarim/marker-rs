#!/usr/bin/env bash
# parity/fonts.sh <corpus-dir>: compare the glyphs of the fonts that end up in
# the PDF files: outlines, advance widths and character map.
source "$(dirname "$0")/common.sh"
corpus=${1%/} name=$(corpus_name "$1") status=0
export PARITY_JOBS=${PARITY_JOBS:-4}
ref=$STAGES/ref/fonts/$name out=$STAGES/rs/fonts/$name
reference fonts "$corpus" "$ref" 2> "$D/tmp/fonts-$name.log" && port fonts "$corpus" "$out" 2>> "$D/tmp/fonts-$name.log" \
  && nice "$PY" "$here/fonts.py" "$corpus" "$ref" "$out" || status=1
verdict $status
