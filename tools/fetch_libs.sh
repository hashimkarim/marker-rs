#!/usr/bin/env bash
# tools/fetch_libs.sh <folder>: PDFium and ONNX Runtime for this system, as
# their projects publish them, with their licences. The programs load them.
# On Windows also Microsoft's C++ runtime, from the Visual Studio of this
# machine: ONNX Runtime needs it, and Windows does not have it.
set -euo pipefail
mkdir -p "$1/licenses" && cd "$1"
get() { # file url sha256
  curl -sSLf --retry 3 -o "$1" "$2"
  local sum
  sum=$( (sha256sum "$1" 2> /dev/null || shasum -a 256 "$1") | cut -d' ' -f1)
  [[ $sum == "$3" ]] || { echo "$2 has the SHA-256 $sum"; exit 1; }
}
case $(uname -s)-$(uname -m) in
  Linux-x86_64)
    pdfium=linux-x64 pdfium_sum=e21257c643592dc8eaf284f5f54cd7eca5e1694ff35a5b2158a351931bea107f pdfium_file=lib/libpdfium.so
    ort=onnxruntime-linux-x64-1.32.0.tgz ort_sum=bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503
    ort_file=libonnxruntime.so.1.32.0 ort_name=libonnxruntime.so ;;
  Darwin-arm64)
    pdfium=mac-arm64 pdfium_sum=95d44263629eb8d0f6a619d5443da1ed449d4f916b26f4df1878ad4d5a64b0fc pdfium_file=lib/libpdfium.dylib
    ort=onnxruntime-osx-arm64-1.32.0.tgz ort_sum=8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043
    ort_file=libonnxruntime.1.32.0.dylib ort_name=libonnxruntime.dylib ;;
  MINGW*-x86_64 | MSYS*-x86_64)
    pdfium=win-x64 pdfium_sum=1a5b95fde0eb446a5709ffc4a2e6691fa2b5ace224cee20dddd16c110c5ce60e pdfium_file=bin/pdfium.dll
    ort=onnxruntime-win-x64-1.32.0.zip ort_sum=aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127
    ort_file=onnxruntime.dll ort_name=onnxruntime.dll ;;
  *) echo "no libraries for $(uname -sm)"; exit 1 ;;
esac
get archive "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F7891/pdfium-$pdfium.tgz" "$pdfium_sum"
tar xzf archive --strip-components=1 "$pdfium_file"
mkdir -p licenses/pdfium && tar xzf archive -C licenses/pdfium --strip-components=1 licenses
get archive "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/$ort" "$ort_sum"
name=${ort%.*}
files=("$name/LICENSE" "$name/ThirdPartyNotices.txt" "$name/lib/$ort_file")
# Only the tar of Windows reads zip archives.
if [[ $ort == *.zip ]]; then /c/Windows/System32/tar.exe -xf archive "${files[@]}"; else tar xzf archive "${files[@]}"; fi
mkdir -p licenses/onnxruntime
mv "$name/lib/$ort_file" "$ort_name"
mv "$name"/{LICENSE,ThirdPartyNotices.txt} licenses/onnxruntime
rm -r archive "$name"
if [[ $ort_name == *.dll ]]; then
  studio=$("$(cygpath "$PROGRAMFILES (x86)")/Microsoft Visual Studio/Installer/vswhere.exe" -latest -products '*' -property installationPath | tr -d '\r')
  runtime=$(printf '%s\n' "$(cygpath "$studio")"/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT | sort -V | tail -1)
  cp "$runtime"/{msvcp140,msvcp140_1,vcruntime140,vcruntime140_1}.dll .
fi
