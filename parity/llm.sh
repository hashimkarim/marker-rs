#!/usr/bin/env bash
# parity/llm.sh <service> <mode> [concurrency]: compare the steps that ask a
# language model. Both sides ask parity/llm_server.py, which speaks the
# interface of the service and makes up answers; no real service is involved.
# What they ask is compared too, with the headers. In modes that need Surya,
# its answers come from parity/surya_server.py.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
source "$(dirname "$0")/alone.sh"
service=$1 mode=$2 many=${3:-1} here=$(dirname "$0") D=$MARKER_RS_DATA
name=$service-$mode-$many port=$((8300 + RANDOM % 300)) py=$D/envs/marker/bin/python
export HOME=$D/home DISABLE_TQDM=1 PARITY_JOBS=${PARITY_JOBS:-3}; mkdir -p "$HOME" "$D/answers"
url=http://127.0.0.1:$port
"$py" "$here/llm_server.py" $port 2> "$D/tmp/llm-server-$name.log" & servers=$!
trap 'kill $servers' EXIT
until curl -sf "$url/health" > /dev/null; do sleep 0.2; done
if [[ $mode == vllm || $mode == balanced ]]; then
  export SURYA_INFERENCE_BACKEND=vllm SURYA_INFERENCE_URL=http://127.0.0.1:$((port + 300))/v1
  "$py" "$here/surya_server.py" $((port + 300)) "$D/answers/$mode-made-up.sqlite" 2> /dev/null & servers+=" $!"
  until curl -sf "${SURYA_INFERENCE_URL%/v1}/health" > /dev/null; do sleep 0.2; done
fi
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
case $service in
  gemini) class=gemini.GoogleGeminiService; own='"gemini_api_key": "key", "thinking_budget": 5'
    export GOOGLE_GEMINI_BASE_URL=$url ;;
  vertex) class=vertex.GoogleVertexService
    own='"vertex_project_id": "project", "vertex_dedicated": true, "max_output_tokens": 9000'
    export GOOGLE_VERTEX_BASE_URL=$url GOOGLE_APPLICATION_CREDENTIALS=$D/tmp/account-$name.json
    openssl genrsa 2048 2> /dev/null | URL=$url python3 -c 'import json, os, sys; json.dump({
      "type": "service_account", "project_id": "p", "private_key_id": "id", "private_key": sys.stdin.read(),
      "client_email": "a@b.c", "client_id": "1", "token_uri": os.environ["URL"] + "/token"}, sys.stdout)' \
      > "$GOOGLE_APPLICATION_CREDENTIALS" ;;
  claude) class=claude.ClaudeService; own='"claude_api_key": "key", "max_claude_tokens": 5000'
    export ANTHROPIC_BASE_URL=$url ;;
  openai) class=openai.OpenAIService; own='"openai_api_key": "key", "openai_base_url": "'$url'/v1", "openai_image_format": "png"' ;;
  azure) class=azure_openai.AzureOpenAIService
    own='"azure_api_key": "key", "azure_endpoint": "'$url'", "azure_api_version": "v1", "deployment_name": "dep"' ;;
  openrouter) class=openrouter.OpenRouterService; own='"openrouter_base_url": "'$url'/r/v1"'
    export OPENROUTER_API_KEY=key ;;
  ollama) class=ollama.OllamaService; own='"ollama_base_url": "'$url'"' ;;
esac
export LLM_CONFIG='{"mode": "'$mode'", "use_llm": true, "llm_service": "marker.services.'$class'", "max_concurrency": '$many',
  "timeout": 15, "retry_wait_time": 0, "redo_inline_math": true, "extract_images": false,
  "block_correction_prompt": "Fix it.", '$own${LLM_MORE:+, $LLM_MORE}'}'
for corpus in ${CORPORA:-docs olmocr}; do
  in=$D/bench/$corpus; [[ $corpus == olmocr ]] && in=$D/bench/olmocr/pdfs
  ref=$D/stages/ref/llm/$name/$corpus rs=$D/stages/rs/llm/$name/$corpus
  mkdir -p "$ref" "$rs"
  if [[ ${REF:-0} == 1 || ! -f $ref.questions ]]; then
    curl -s "$url/questions" > /dev/null
    nice "$py" "$here/reference.py" llm "$in" "$ref" 2> "$D/tmp/llm-$name-py.log"
    curl -s "$url/questions" | sed "s/127.0.0.1:$port/server/g" > "$ref.questions"
  fi
  curl -s "$url/questions" > /dev/null
  nice "$D/target/release/parity" llm "$in" "$rs" 2> "$D/tmp/llm-$name-rs.log"
  curl -s "$url/questions" | sed "s/127.0.0.1:$port/server/g" > "$rs.questions"
  echo "== $service, $mode, $many at a time, $corpus"
  python3 "$here/compare.py" "$ref" "$rs"
  python3 - "$ref.questions" "$rs.questions" <<'P'
import json, sys
from collections import Counter
a, b = (Counter(json.load(open(p))) for p in sys.argv[1:])
print(f"questions: {sum(a.values())} by Python, {sum(b.values())} by the port, {sum((a & b).values())} the same")
for side, extra in (("Python", a - b), ("port", b - a)):
    for question in sorted(extra)[:3]:
        print(f"only {side}: {question[:600]}")
P
done
