#!/usr/bin/env bash
# parity/get_avif.sh <folder>: the public AVIF test files of libavif and the
# Alliance for Open Media (up to 3 MB each), and files that Pillow writes.
set -euo pipefail
source "$(dirname "$0")/../env.sh"
out=$1 here=$(realpath "$(dirname "$0")"); mkdir -p "$out"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
for source in libavif:tests/data av1-avif:testFiles; do
  name=${source%%:*} folder=${source#*:}
  git -c http.userAgent=git clone -q --depth 1 --filter=blob:none --sparse "https://github.com/AOMediaCodec/$name" "$work/$name"
  git -c http.userAgent=git -C "$work/$name" sparse-checkout set "$folder"
  find "$work/$name/$folder" -name '*.avif' -size -3M | while read -r file; do
    rest=${file#"$work/$name/$folder/"}
    cp "$file" "$out/${name}_${rest//\//_}"
  done
done
"$MARKER_RS_DATA/envs/marker/bin/python" -I "$here/make_avif.py" "$MARKER_RS_DATA/bench/sub10" "$out"
