#!/usr/bin/env bash
# parity/surya.sh <balanced|vllm> <made-up|real>: compare a mode that needs
# Surya. Both sides ask parity/surya_server.py, which gives the same answer to
# the same question. `made-up` answers need no model; `real` ones come from
# llama-server the first time and are kept. What both sides ask is compared too.
source "$(dirname "$0")/common.sh"
stage=$1 answers=$2 status=0
port=$((8700 + RANDOM % 200))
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
"$PY" "$here/surya_server.py" $port "$D/answers/$stage-$answers.sqlite" $upstream 2> "$D/tmp/surya-server.log" &
server=$!
trap 'kill $server ${llama:-}' EXIT
export SURYA_INFERENCE_URL=http://127.0.0.1:$port/v1 DISABLE_TQDM=1
until curl -sf "http://127.0.0.1:$port/health" > /dev/null; do kill -0 $server || exit 1; sleep 0.2; done
export PARITY_JOBS=${PARITY_JOBS:-3}
for corpus in ${CORPORA:-docs olmocr}; do
  in=$(corpus_dir "$corpus") ref=$STAGES/ref/$stage-$answers/$corpus rs=$STAGES/rs/$stage-$answers/$corpus
  echo "== $stage, $answers answers, $corpus"
  [[ -f $ref.questions ]] || rm -rf "$ref"
  with_questions "http://127.0.0.1:$port" "$stage" "$in" "$ref" "$rs" 2> "$D/tmp/surya-$stage.log" || status=1
done
verdict $status
