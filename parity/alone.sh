# PDFium's answers can depend on the documents a process opened before, so
# documents that differ are repeated on both sides in processes of their own.
repeat_alone() { # stage corpus-dir list-of-differing-files work-dir [compare.py options]
  local stage=$1 corpus=$2 list=$3 alone=$4 count name; shift 4
  count=$(wc -l < "$list")
  (( count > 0 && count <= ${ALONE_MAX:-20} )) || return 0
  rm -rf "$alone"; mkdir -p "$alone"
  while read -r name; do
    mkdir -p "$alone/in/$(dirname "$name")"
    local file=${name%.json}; [[ -e $corpus/$file ]] || file+=.pdf
    ln -s "$corpus/$file" "$alone/in/$file"
  done < "$list"
  PARITY_ALONE=1 nice "$MARKER_RS_DATA/envs/marker/bin/python" "$here/reference.py" "$stage" "$alone/in" "$alone/ref"
  PARITY_ALONE=1 nice "$MARKER_RS_DATA/target/release/parity" "$stage" "$alone/in" "$alone/rs"
  echo "== those $count in processes of their own"
  python3 "$here/compare.py" "$alone/ref" "$alone/rs" "$@"
}
