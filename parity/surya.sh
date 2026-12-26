#!/usr/bin/env bash
# parity/surya.sh <balanced|vllm> <made-up|real>: compare a mode that needs
# Surya. Both sides ask parity/surya_server.py, which gives the same answer to
# the same question. `made-up` answers need no model; `real` ones come from
# llama-server the first time and are kept. A question that only the port asks
# counts as new in the second line of counts and has to be explained.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
source "$(dirname "$0")/alone.sh"
stage=$1 answers=$2 here=$(dirname "$0") D=$MARKER_RS_DATA
port=$((8700 + RANDOM % 200)) py=$D/envs/marker/bin/python
export HOME=$D/home; mkdir -p "$HOME" "$D/answers"
upstream=
if [[ $answers == real ]]; then
  export SURYA_INFERENCE_BACKEND=llamacpp
  gguf=$(echo "$D"/hf/hub/models--datalab-to--surya-ocr-2.5-gguf/snapshots/*)
  "$D"/tools/llama.cpp/*/llama-server -m "$gguf/surya-2.5.gguf" --mmproj "$gguf/surya-2.5-mmproj.gguf" -ngl 99 \
    --host 127.0.0.1 --port $((port + 200)) --parallel "${SLOTS:-4}" --ctx-size $((12288 * ${SLOTS:-4})) \
    --alias datalab-to/surya-ocr-2.5 --jinja --special > "$D/tmp/llama-server.log" 2>&1 &
  llama=$!
  upstream=http://127.0.0.1:$((port + 200))
  until curl -sf "$upstream/health" > /dev/null; do kill -0 $llama || exit 1; sleep 1; done
else
  export SURYA_INFERENCE_BACKEND=vllm
fi
"$py" "$here/surya_server.py" $port "$D/answers/$stage-$answers.sqlite" $upstream 2> "$D/tmp/surya-server.log" &
server=$!
trap 'kill $server ${llama:-}' EXIT
export SURYA_INFERENCE_URL=http://127.0.0.1:$port/v1 DISABLE_TQDM=1
until curl -sf "http://127.0.0.1:$port/health" > /dev/null; do sleep 0.2; done
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*) PARITY_JOBS=${PARITY_JOBS:-3}
for corpus in ${CORPORA:-docs olmocr}; do
  in=$D/bench/docs; [[ $corpus == olmocr ]] && in=$D/bench/olmocr/pdfs
  [[ $corpus == docs || $corpus == olmocr ]] || in=$D/bench/$corpus
  ref=$D/stages/ref/$stage-$answers/$corpus rs=$D/stages/rs/$stage-$answers/$corpus
  if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
    nice "$py" "$here/reference.py" "$stage" "$in" "$ref" 2> "$D/tmp/surya-$stage-py.log"
  fi
  echo "after Python: $(curl -s "http://127.0.0.1:$port/count")"
  nice "$D/target/release/parity" "$stage" "$in" "$rs" 2> "$D/tmp/surya-$stage-rs.log"
  echo "after the port: $(curl -s "http://127.0.0.1:$port/count")"
  echo "== $stage, $answers answers, $corpus"
  list=$D/tmp/$stage-$answers-$corpus.differing
  python3 "$here/compare.py" "$ref" "$rs" --differing "$list"
  repeat_alone "$stage" "$in" "$list" "$D/stages/alone/$stage-$answers/$corpus" 2> /dev/null
done
