#!/usr/bin/env bash
# parity/fonts.sh <corpus-dir>: compare the glyphs of the fonts that end up in
# the PDF files: outlines, advance widths and character map, within one unit.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA here=$(dirname "$0") corpus=${1%/} name=$(basename "$1")
export PARITY_JOBS=${PARITY_JOBS:-4}
ref=$D/stages/ref/fonts/$name port=$D/stages/rs/fonts/$name
if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
  nice "$D/envs/marker/bin/python" -W ignore "$here/reference.py" fonts "$corpus" "$ref" 2> "$D/tmp/fonts-$name.log"
fi
rm -rf "$port"
nice "$D/target/release/parity" fonts "$corpus" "$port" 2>&1 | tail -20
nice "$D/envs/marker/bin/python" "$here/fonts.py" "$ref" "$port"
