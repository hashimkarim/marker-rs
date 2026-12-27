#!/usr/bin/env bash
# parity/heavy.sh: send files that need more memory than there is
# (parity/make_heavy.py) to `marker_server`, two at a time and with good ones
# between them. The server may take no more than MEMORY. It has to answer every
# request, the good ones with a document, and Linux may not have ended any of
# its processes for lack of memory: in a container that can end them all. Then
# the same with `marker`. No comparison: Python's server ends.
source "$(dirname "$0")/common.sh"
ulimit -c 0
in=$D/bench/heavy out=$D/tmp/heavy status=0 unit=marker-heavy-$$
[[ -d $in ]] || "$PY" -I "$here/make_heavy.py" "$in" || verdict 1
rm -rf "$out"; mkdir -p "$out/in"
limit=(systemd-run --user --scope -q -p MemoryMax="${MEMORY:-4G}" -p MemorySwapMax=0)
port=$(free_port)
MARKER_ALLOWED_DIR=$D/bench nice "${limit[@]}" --unit=$unit "$PROGRAMS/marker_server" --port $port 2> "$out/server.log" & server=$!
trap 'kill $server 2> /dev/null' EXIT
until curl -sf "http://127.0.0.1:$port/info" > /dev/null; do kill -0 $server || verdict 1; sleep 0.2; done
group=/sys/fs/cgroup$(cut -d: -f3 "/proc/$(pgrep -f "marker_server --port $port" | head -1)/cgroup")
[[ -f $group/memory.events ]] || { echo "no control group"; verdict 1; }
ask() { # name file
  curl -s --max-time 600 -H 'Content-Type: application/json' -d "{\"filepath\": \"$2\", \"mode\": \"no_ocr\"}" "http://127.0.0.1:$port/marker" > "$out/$1.json"
}
good=("$D"/bench/sub10/*.pdf) requests=()
for file in "$in"/*; do
  while (( $(jobs -rp | wc -l) > 2 )); do wait -n; done
  ask "$(basename "$file")" "$file" & requests+=($!)
  ask "good-$(basename "$file")" "${good[${#requests[@]}]}" & requests+=($!)
done
wait "${requests[@]}"
ask good-last "${good[0]}"
for file in "$in"/*; do
  grep -qE '"success": ?(true|false)' "$out/$(basename "$file").json" || { echo "FAIL: no answer for $(basename "$file")"; status=1; }
  echo "$(basename "$file"): $(grep -oE '"success": ?(true|false)' "$out/$(basename "$file").json")"
done
for file in "$out"/good-*.json; do grep -qE '"success": ?true' "$file" || { echo "FAIL: $(basename "$file" .json) was not converted"; status=1; }; done
kill -0 $server || { echo "FAIL: the server ended"; status=1; }
grep -qx "oom_kill 0" "$group/memory.events" || { echo "FAIL: Linux ended a process: $(grep oom_kill "$group/memory.events" | tr '\n' ' ')"; status=1; }
echo "peak: $(( $(cat "$group/memory.peak") >> 20 )) MB"
kill $server; wait $server 2> /dev/null

ln -s "$in"/* "${good[@]:0:3}" "$out/in"
nice "${limit[@]}" "$PROGRAMS/marker" "$out/in" --workers 1 --mode no_ocr --output_dir "$out/all" 2> "$out/all.log" || { echo "FAIL: marker stopped"; status=1; }
for file in "${good[@]:0:3}"; do
  [[ -e $out/all/$(basename "$file" .pdf)/$(basename "$file" .pdf).md ]] || { echo "FAIL: marker did not convert $(basename "$file")"; status=1; }
done
verdict $status
