#!/usr/bin/env bash
# tools/package.sh <folder>: the programs with the libraries they load and all
# licences, in a new folder that runs on its own. With TARGET set, such as
# x86_64-unknown-linux-gnu.2.28, it builds for that version of glibc, which
# needs cargo-zigbuild. Then converts a PDF with it as a user without any setup
# would, and checks that nothing is kept for Microsoft.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "$1")
[[ ! -e $out ]] || { echo "$out exists"; exit 1; }
built=${CARGO_TARGET_DIR:-target}
if [[ -n ${TARGET:-} ]]; then
  cargo zigbuild --release -p marker-cli --target "$TARGET"
  built+=/x86_64-unknown-linux-gnu
else
  cargo build --release -p marker-cli
fi
mkdir -p "$out"
cp "$built"/release/{marker,marker_single,marker_server,marker_gui} "$out"
cp -r LICENSE README.md THIRD_PARTY.md licenses "$out"
tools/fetch_libs.sh "$out"
if [[ -n ${TARGET:-} ]]; then
  newest=$(objdump -T "$out"/marker* "$out"/*.so | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -1)
  [[ $(printf '%s\n' "$newest" "GLIBC_${TARGET#*gnu.}" | sort -V | tail -1) == "GLIBC_${TARGET#*gnu.}" ]] || { echo "needs $newest"; exit 1; }
fi

home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
env -i HOME="$home" PATH=/usr/bin "$out/marker_single" tools/sample.pdf --mode fast --output_dir "$home/out" 2> "$home/log" || { cat "$home/log"; exit 1; }
grep -q 'A page to try' "$home/out/sample/sample.md" || { echo "the text is not there"; exit 1; }
[[ -z $(find "$home" -ipath '*microsoft*') ]] || { echo "ONNX Runtime keeps reports"; exit 1; }
echo "PASS: $(du -sh "$out" | cut -f1) in $out"
