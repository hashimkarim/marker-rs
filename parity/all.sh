#!/usr/bin/env bash
# parity/all.sh [pattern]: run every comparison (those whose name matches the
# pattern), several at a time, and list what passed. What each one said is in
# $MARKER_RS_DATA/tmp/all/. LANES sets how many run at once.
source "$(dirname "$0")/common.sh"
logs=$D/tmp/all; mkdir -p "$logs"
B=$D/bench

# The comparable books: Python needs more memory than there is for
# mahabharata, and crashes on jlreq-in-english.
if [[ ! -d $B/books-output ]]; then
  mkdir "$B/books-output"
  for f in "$B"/office/epub/*; do
    [[ $f == *mahabharata* || $f == *jlreq-in-english* ]] || ln -s "$f" "$B/books-output/"
  done
fi

list() {
  cat << END
pdftext|stage.sh pdftext
provider|stage.sh provider
indra|stage.sh indra
debug|stage.sh debug docs-small olmocr
no_ocr|stage.sh no_ocr docs olmocr tracemonkey
no_ocr-pdfjs|env ALONE_MAX=60 KNOWN=$here/pdfjs-no_ocr.known stage.sh no_ocr pdfjs
fast|stage.sh fast docs olmocr tracemonkey
table|stage.sh table
ocr|stage.sh ocr
configs|stage.sh configs sub10
ops|ops.sh
calls|calls.sh
images|images.sh
balanced|surya.sh balanced made-up
balanced-more|env CORPORA="images tracemonkey" surya.sh balanced made-up
balanced-real|env CORPORA="sub10 docs olmocr" surya.sh balanced real
vllm|env CORPORA="sub10 docs olmocr" surya.sh vllm made-up
table_balanced|surya.sh table_balanced made-up
ocr_balanced|surya.sh ocr_balanced made-up
llm-gemini|env CORPORA="sub10 docs olmocr" llm.sh gemini fast
llm-vertex|env CORPORA=sub10 llm.sh vertex fast
llm-claude|env CORPORA=sub10 llm.sh claude fast
llm-openai|env CORPORA=sub10 llm.sh openai fast
llm-openai-3|env CORPORA=sub10 llm.sh openai fast 3
llm-azure|env CORPORA=sub10 llm.sh azure fast
llm-openrouter|env CORPORA=sub10 llm.sh openrouter fast
llm-ollama|env CORPORA=sub10 llm.sh ollama fast
llm-gemini-vllm|env CORPORA="sub10 docs olmocr" llm.sh gemini vllm
llm-vertex-vllm|env CORPORA=olmocr llm.sh vertex vllm
llm-claude-vllm|env CORPORA=olmocr llm.sh claude vllm
llm-openai-vllm|env CORPORA="docs olmocr" llm.sh openai vllm 3
llm-openrouter-vllm|env CORPORA="docs olmocr" llm.sh openrouter vllm
docx|files.sh $B/office/docx html layout pdf no_ocr
pptx|files.sh $B/office/pptx html layout pdf no_ocr
xlsx|files.sh $B/office/xlsx html layout pdf no_ocr
epub|env ANY_ERROR=1 files.sh $B/office/epub html
epub-output|env ANY_ERROR=1 PARITY_JOBS=1 files.sh $B/books-output layout pdf no_ocr
html|files.sh $B/html dom layout pdf no_ocr
weasy|files.sh $B/weasy dom styles boxes layout
weasy-pdf|env KNOWN=$here/weasy-pdf.known files.sh $B/weasy pdf
books|env ANY_ERROR=1 files.sh $B/books html dom layout pdf
deep|files.sh $B/deep html dom
deep-output|env KNOWN=$here/deep.known files.sh $B/deep pdf no_ocr
deep-pages|files.sh $B/deep-pages pdf no_ocr
packages|env ANY_ERROR=1 files.sh $B/packages html
sheets|files.sh $B/sheets html layout pdf
woff2|files.sh $B/woff2 layout pdf no_ocr
broken-zips|files.sh $B/broken-zips html
web|env KNOWN=$here/web.known files.sh $B/web no_ocr
image-files|files.sh $B/images no_ocr fast
html-fast|files.sh $B/html-sample fast
office-fast|env KNOWN=$here/office-sample-fast.known files.sh $B/office-sample fast
office-sample|files.sh $B/office-sample no_ocr
fonts|fonts.sh $B/html
fonts-weasy|fonts.sh $B/weasy
fonts-woff2|fonts.sh $B/woff2
commands|commands.sh
server|server.sh
backends|$PY $here/backends.py
hostile|hostile.sh
exits|exits.sh
heavy|heavy.sh
memory|$PY $here/memory.py
no_ocr-papers|env KNOWN=$here/papers-no_ocr.known stage.sh no_ocr papers
fast-papers|stage.sh fast papers
END
}
run() { # name command
  local start=$SECONDS code
  (cd "$here/.." && PATH=$here:$PATH bash -c "$2") > "$logs/$1.txt" 2>&1; code=$?
  echo "$([[ $code == 0 ]] && echo PASS || echo "FAIL ($code)")  $1  $((SECONDS - start)) s"
}
export -f run; export here logs
list | awk -F"|" -v p="${1:-.}" '$1 ~ p' \
  | xargs -P "${LANES:-3}" -d '\n' -I{} bash -c 'line=$1; run "${line%%|*}" "${line#*|}"' - {} | tee "$logs/result.txt"
! grep -q FAIL "$logs/result.txt"
