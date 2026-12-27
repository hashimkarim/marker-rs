#!/usr/bin/env bash
# parity/images.sh [images] [odd-images] [avif]: decode and enlarge image files
# of every format, compare the pixels with Python's.
source "$(dirname "$0")/common.sh"
export HOME=$D/home
declare -A made_by=([images]=make_images.py [odd-images]=make_odd_images.py [avif]=make_avif.py)
status=0
[[ $# -gt 0 ]] || set -- images odd-images avif
for name in "$@"; do
  [[ $name != avif || -d $D/bench/avif ]] || "$here/get_avif.sh" "$D/bench/avif"
  [[ -d $D/bench/$name ]] || "$PY" -W ignore "$here/${made_by[$name]}" "$D/bench/sub10" "$D/bench/$name"
  known=(); [[ ! -f $here/$name.known ]] || known=(--known "$here/$name.known")
  echo "== $name"
  check images "$D/bench/$name" "$STAGES/ref/images/$name" "$STAGES/rs/images/$name" "${known[@]}" || status=1
done
verdict $status
