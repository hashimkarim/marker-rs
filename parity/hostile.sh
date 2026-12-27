#!/usr/bin/env bash
# parity/hostile.sh: convert the files of parity/make_hostile.py, whose numbers
# ask for far more memory than there is. The port may refuse a file or convert
# it, but it may not crash, hang or run out of memory. Then the same files go
# through `marker` with one worker, together with good ones, which must all be
# converted, and through the HTTP server, which must go on. No comparison:
# Python fails for lack of memory, or takes it all.
source "$(dirname "$0")/common.sh"
ulimit -c 0
in=$D/bench/hostile out=$D/tmp/hostile mode=${MODE:-no_ocr} status=0
[[ -d $in ]] || "$PY" -I "$here/make_hostile.py" "$in" || verdict 1
rm -rf "$out"; mkdir -p "$out"/{one,all,in,served}
# More memory than this ends the process.
limit=(systemd-run --user --scope -q -p MemoryMax="${MEMORY:-6G}" -p MemorySwapMax=0)
one() { # file
  local name; name=$(basename "$1")
  timeout "${SECONDS_EACH:-60}" "${limit[@]}" "$PROGRAMS/marker_single" "$1" --mode "$mode" --output_dir "$out/one" > "$out/one/$name.log" 2>&1
  case $? in
    0) echo "$name: converted" ;;
    1) echo "$name: refused: $(tail -n 1 "$out/one/$name.log" | cut -c1-150)" ;;
    124) echo "$name: FAIL: takes too long"; return 1 ;;
    *) echo "$name: FAIL: $(tail -n 1 "$out/one/$name.log" | cut -c1-150)"; return 1 ;;
  esac
}
pids=()
for file in "$in"/*; do
  while (( $(jobs -rp | wc -l) >= 3 )); do wait -n; done
  one "$file" & pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid" || status=1; done

good=$(ls "$D"/bench/sub10/*.pdf | head -1)
ln -s "$in"/* "$out/in"
ln -s "$good" "$out/in/a-good.pdf"; ln -s "$good" "$out/in/page-ok.pdf"; ln -s "$good" "$out/in/zz-good.pdf"
"${limit[@]}" "$PROGRAMS/marker" "$out/in" --workers 1 --mode "$mode" --output_dir "$out/all" 2> "$out/all.log" || { echo "FAIL: marker stopped"; status=1; }
for name in a-good page-ok zz-good; do
  [[ -s $out/all/$name/$name.md ]] || { echo "FAIL: $name.pdf is not converted"; status=1; }
done

port=$((8600 + RANDOM % 100))
MARKER_ALLOWED_DIR=$D/bench "${limit[@]}" "$PROGRAMS/marker_server" --port $port 2> "$out/server.log" & server=$!
trap 'pkill -P $server; kill $server 2> /dev/null' EXIT
until curl -sf "http://127.0.0.1:$port/info" > /dev/null; do kill -0 $server || verdict 1; sleep 0.5; done
ask() { curl -s --max-time 120 -H 'Content-Type: application/json' -d "{\"filepath\": \"$1\", \"mode\": \"$mode\"}" "http://127.0.0.1:$port/marker"; }
for file in "$in"/*; do
  while (( $(jobs -rp | wc -l) >= 5 )); do wait -n; done
  ask "$file" > "$out/served/$(basename "$file").json" &
done
sleep 1; while (( $(jobs -rp | wc -l) > 1 )); do wait -n; done
for file in "$out"/served/*; do grep -qE '"success"|"detail"' "$file" || { echo "FAIL: no answer for $(basename "$file" .json)"; status=1; }; done
ask "$good" | grep '"success":true' > /dev/null || { echo "FAIL: the server does not go on"; status=1; }
verdict $status
