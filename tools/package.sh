#!/usr/bin/env bash
# tools/package.sh <folder>: the programs with the libraries they load, in a
# new folder that runs without env.sh. Then converts a PDF with it as a user
# without any setup would, and checks that nothing is kept for Microsoft.
set -euo pipefail
cd "$(dirname "$0")/.."
source env.sh
out=$(realpath -m "$1")
[[ ! -e $out ]] || { echo "$out exists"; exit 1; }
cargo build --release -p marker-cli
mkdir -p "$out"
cp "$CARGO_TARGET_DIR"/release/{marker,marker_single,marker_server,marker_gui} "$out"
cp -L "$PDFIUM_LIB" "$ORT_DYLIB_PATH" "$out"
cp -r LICENSE THIRD_PARTY.md licenses "$out"

home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
pdf=$(find "$MARKER_RS_DATA/bench/sub10" -name '*.pdf' | sort | head -1)
env -i HOME="$home" PATH=/usr/bin "$out/marker_single" "$pdf" --mode fast --output_dir "$home/out" 2> "$home/log" || { cat "$home/log"; exit 1; }
[[ -n $(find "$home/out" -name '*.md' -size +0) ]] || { echo "no Markdown"; exit 1; }
[[ -z $(find "$home" -ipath '*microsoft*') ]] || { echo "ONNX Runtime keeps reports"; exit 1; }
echo "PASS: $(du -sh "$out" | cut -f1) in $out"
