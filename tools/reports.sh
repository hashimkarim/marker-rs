#!/usr/bin/env bash
# tools/reports.sh <home>: fails if ONNX Runtime has kept anything to report in
# a home folder. On Windows it gives events to the system instead, which
# package.yml traces.
set -euo pipefail
found=$(find "$1" -ipath '*microsoft*onnxruntime*')
[[ -z $found ]] || { echo "$found"; exit 1; }
