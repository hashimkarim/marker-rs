#!/usr/bin/env bash
# parity/images.sh: decode and enlarge image files of every format, compare
# the pixels with Python's.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA here=$(dirname "$0") py=$MARKER_RS_DATA/envs/marker/bin/python
export HOME=$D/home
one() { # corpus-name script
  [[ -d $D/bench/$1 ]] || "$py" -W ignore "$here/$2" "$D/bench/sub10" "$D/bench/$1"
  [[ ${REF:-0} == 0 && -d $D/stages/ref/images/$1 ]] || nice "$py" -W ignore "$here/reference.py" images "$D/bench/$1" "$D/stages/ref/images/$1"
  rm -rf "$D/stages/rs/images/$1"
  nice "$D/target/release/parity" images "$D/bench/$1" "$D/stages/rs/images/$1"
  echo "== $1"
  python3 "$here/compare.py" "$D/stages/ref/images/$1" "$D/stages/rs/images/$1" "${@:3}"
}
one images make_images.py
one odd-images make_odd_images.py --known "$here/odd-images.known"
[[ -d $D/bench/avif ]] || "$here/get_avif.sh" "$D/bench/avif"
one avif make_avif.py --known "$here/avif.known"
