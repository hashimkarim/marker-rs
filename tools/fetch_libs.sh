#!/usr/bin/env bash
# tools/fetch_libs.sh <folder>: PDFium and ONNX Runtime for Linux x86-64, as
# their projects publish them, with their licences. The programs load them.
set -euo pipefail
mkdir -p "$1/licenses" && cd "$1"
get() { # url sha256
  curl -sSLf --retry 3 -o archive.tgz "$1"
  sha256sum --quiet -c <<< "$2  archive.tgz"
}
get https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F7891/pdfium-linux-x64.tgz \
  e21257c643592dc8eaf284f5f54cd7eca5e1694ff35a5b2158a351931bea107f
tar xzf archive.tgz --strip-components=1 lib/libpdfium.so
mkdir -p licenses/pdfium && tar xzf archive.tgz -C licenses/pdfium --strip-components=1 licenses
get https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-x64-1.32.0.tgz \
  bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503
name=onnxruntime-linux-x64-1.32.0
mkdir -p licenses/onnxruntime
tar xzf archive.tgz "$name"/{LICENSE,ThirdPartyNotices.txt,lib/libonnxruntime.so.1.32.0}
mv "$name/lib/libonnxruntime.so.1.32.0" libonnxruntime.so
mv "$name"/{LICENSE,ThirdPartyNotices.txt} licenses/onnxruntime
rm -r archive.tgz "$name"
