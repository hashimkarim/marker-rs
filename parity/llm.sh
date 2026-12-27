#!/usr/bin/env bash
# parity/llm.sh <service> <mode> [concurrency]: compare the steps that ask a
# language model. Both sides ask parity/llm_server.py, which speaks the
# interface of the service and makes up answers; no real service is involved.
# What they ask is compared too, with the headers. In modes that need Surya,
# its answers come from parity/surya_server.py.
source "$(dirname "$0")/common.sh"
service=$1 mode=$2 many=${3:-1} status=0
name=$service-$mode-$many port=$((8300 + RANDOM % 300))
export HOME=$D/home DISABLE_TQDM=1 PARITY_JOBS=${PARITY_JOBS:-3}; mkdir -p "$HOME" "$D/answers"
url=http://127.0.0.1:$port
"$PY" "$here/llm_server.py" $port 2> "$D/tmp/llm-server-$name.log" & servers=$!
trap 'kill $servers' EXIT
until curl -sf "$url/health" > /dev/null; do kill -0 $servers || exit 1; sleep 0.2; done
if [[ $mode == vllm || $mode == balanced ]]; then
  export SURYA_INFERENCE_BACKEND=vllm SURYA_INFERENCE_URL=http://127.0.0.1:$((port + 300))/v1
  "$PY" "$here/surya_server.py" $((port + 300)) "$D/answers/$mode-made-up.sqlite" 2> /dev/null & servers+=" $!"
  until curl -sf "${SURYA_INFERENCE_URL%/v1}/health" > /dev/null; do sleep 0.2; done
fi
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
  echo "== $service, $mode, $many at a time, $corpus"
  with_questions "$url" llm "$(corpus_dir "$corpus")" "$STAGES/ref/llm/$name/$corpus" "$STAGES/rs/llm/$name/$corpus" \
    2> "$D/tmp/llm-$name.log" || status=1
done
verdict $status
