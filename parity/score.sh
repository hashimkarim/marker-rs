#!/usr/bin/env bash
# parity/score.sh <name> <markdown-dir>: score a run on the olmOCR-Bench sample
# with the upstream scorer. The folder holds <suite>/<page>.md, or
# <suite>/<page>/<page>.md as `marker` writes it. Every page has to be there.
set -euo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA name=$1 run=$(realpath "$2") data=$D/score/$1 out=$D/score/$1.txt
export PLAYWRIGHT_BROWSERS_PATH=$D/tools/playwright PYTHONPATH=$D/bench/olmocr-src
rm -rf "$data"; mkdir -p "$data"
ln -s "$D"/bench/olmocr/pdfs "$D"/bench/olmocr/*.jsonl "$data"
for pdf in "$data"/pdfs/*/*.pdf; do
  suite=$(basename "$(dirname "$pdf")") page=$(basename "$pdf" .pdf) target=$data/$name/$suite
  mkdir -p "$target"
  md=$run/$suite/$page.md; [[ -e $md ]] || md=$run/$suite/$page/$page.md
  [[ -e $md ]] || { echo "FAIL: no result for $suite/$page"; exit 1; }
  cat "$md" > "$target/${page}_pg1_repeat1.md"
done
cd "$data"
nice "$D/envs/scorer/bin/python" -m olmocr.bench.benchmark --dir "$data" --candidate "$name" > "$out" 2>&1
grep -q 'Final Summary' "$out" || { tail "$out"; echo FAIL; exit 1; }
sed -n '/Final Summary/,$p' "$out"
