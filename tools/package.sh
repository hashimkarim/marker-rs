#!/usr/bin/env bash
# tools/package.sh <folder>: the programs with the libraries they load and all
# licences, in a new folder that runs on its own, for the system that this runs
# on (Linux x86-64, macOS arm64, or Windows x64 in Git Bash). With TARGET set,
# such as x86_64-unknown-linux-gnu.2.28, it builds for that version of glibc,
# which needs cargo-zigbuild. Then converts a PDF with it as a user without any
# setup would, and checks that nothing is kept for Microsoft.
set -euo pipefail
out=$1
[[ $out == /* ]] || out=$PWD/$out
cd "$(dirname "$0")/.."
[[ ! -e $out ]] || { echo "$out exists"; exit 1; }
built=${CARGO_TARGET_DIR:-target}
# The oldest macOS that ONNX Runtime is made for.
export MACOSX_DEPLOYMENT_TARGET=14.0
if [[ -n ${TARGET:-} ]]; then
  cargo zigbuild --release -p marker-cli --target "$TARGET"
  built+=/x86_64-unknown-linux-gnu
else
  cargo build --release -p marker-cli
fi
exe=
[[ $(uname -s) != MINGW* && $(uname -s) != MSYS* ]] || exe=.exe
mkdir -p "$out"
for program in marker marker_single marker_server marker_gui; do
  cp "$built/release/$program$exe" "$out"
done
cp -r LICENSE README.md THIRD_PARTY.md licenses "$out"
tools/fetch_libs.sh "$out"
if [[ -n ${TARGET:-} ]]; then
  newest=$(objdump -T "$out"/marker* "$out"/*.so | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -1)
  [[ $(printf '%s\n' "$newest" "GLIBC_${TARGET#*gnu.}" | sort -V | tail -1) == "GLIBC_${TARGET#*gnu.}" ]] || { echo "needs $newest"; exit 1; }
fi

home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
# A user's environment, and not that of CI, where ONNX Runtime never reports.
clean=(env -i HOME="$home" PATH=/usr/bin)
if [[ -n $exe ]]; then
  windows=$(cygpath -w "$home")
  clean=(env -i USERPROFILE="$windows" LOCALAPPDATA="$windows" APPDATA="$windows" TEMP="$windows" TMP="$windows"
    SYSTEMROOT="$SYSTEMROOT" PATH=/c/Windows/System32)
fi
"${clean[@]}" "$out/marker_single$exe" tools/sample.pdf --mode fast --output_dir "$home/out" 2> "$home/log" || { cat "$home/log"; exit 1; }
grep -q 'A page to try' "$home/out/sample/sample.md" || { echo "the text is not there"; exit 1; }
tools/reports.sh "$home" || { echo "ONNX Runtime keeps reports"; exit 1; }
echo "PASS: $(du -sh "$out" | cut -f1) in $out"
