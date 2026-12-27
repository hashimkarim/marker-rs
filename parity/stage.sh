#!/usr/bin/env bash
# parity/stage.sh <stage> [corpus ...]: dump one stage from the port on the PDF
# corpora and compare it with Python. REF=1 regenerates the Python side. KNOWN
# names a list of files that must differ.
source "$(dirname "$0")/common.sh"
stage=$1 status=0 pids=(); shift
[[ $# -gt 0 ]] || set -- docs olmocr
# Indra uses 4 threads for each document
[[ $stage == pdftext || $stage == provider ]] || export PARITY_JOBS=${PARITY_JOBS:-1}
for corpus in "$@"; do
  check "$stage" "$(corpus_dir "$corpus")" "$STAGES/ref/$stage/$corpus" "$STAGES/rs/$stage/$corpus" \
    ${KNOWN:+--known "$KNOWN"} \
    > "$D/tmp/$stage-$corpus.txt" 2>&1 & pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid" || status=1; done
for corpus in "$@"; do echo "== $stage $corpus"; tail -n "${LINES_SHOWN:-40}" "$D/tmp/$stage-$corpus.txt"; done
verdict $status
