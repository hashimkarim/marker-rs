#!/usr/bin/env bash
# parity/exits.sh: a program that has done its work may not crash while it ends.
# Runs the harness, `marker`, `marker_single` and `marker_server` ROUNDS times
# with a library that makes them end at the worst moment
# (parity/stand_ins/late_unload.c), and without it, and stops them by Ctrl-C in
# the middle of their work. No comparison with Python.
source "$(dirname "$0")/common.sh"
ulimit -c 0
rounds=${ROUNDS:-10} out=$D/tmp/exits
rm -rf "$out"; mkdir -p "$out"/{few,tiny}
gcc -shared -fPIC -O1 -o "$out/late.so" "$here/stand_ins/late_unload.c" || verdict 1
ln -s "$D"/bench/sub10/*.pdf "$out/few"
long=$D/bench/docs/nist-sp-800-37r2.pdf short=$(ls "$D"/bench/sub10/*.pdf | head -1)
html=$(ls "$D"/bench/html-sample/* | head -1)

# want <code> <name> <command>...: runs it with and without the library.
want() {
  local code=$1 name=$2 got late; shift 2
  for late in "" "$out/late.so"; do
    timeout 120 env LD_PRELOAD=$late "$@" > "$out/$name.log" 2>&1; got=$?
    [[ $got == "$code" ]] || { echo "$name${late:+ with late_unload}: exit code $got, not $code"; }
  done
}
# How a program ends after Ctrl-C; one that does not is killed.
stop() { # id
  # Before a program says what to do at Ctrl-C, it has nothing to stop.
  until [[ ! -e /proc/$1 ]] || (( 0x$(awk '/^SigCgt/ {print $2}' /proc/$1/status) >> 1 & 1 )); do sleep 0.01; done
  kill -INT $1
  timeout 60 tail --pid=$1 -f /dev/null || kill -KILL $1
  wait $1
}
# interrupt <seconds> <name> <command>...
interrupt() {
  local after=$1 name=$2 got; shift 2
  "$@" > "$out/$name.log" 2>&1 & local id=$!
  sleep "$after"; stop $id; got=$?
  [[ $got == 130 ]] || echo "$name, stopped after $after s: exit code $got, not 130"
}
served() { # round
  local port=$((8700 + $1)) name=server-$1 file got late
  for late in "" "$out/late.so"; do
    LD_PRELOAD=$late MARKER_ALLOWED_DIR=$D/bench "$PROGRAMS/marker_server" --port $port > "$out/$name.log" 2>&1 & local id=$!
    until curl -sf "http://127.0.0.1:$port/info" > /dev/null; do kill -0 $id || { echo "$name: did not start"; return; }; sleep 0.1; done
    # A second server cannot have the port, and ends with an error.
    want 1 "$name-second" "$PROGRAMS/marker_server" --port $port
    for file in "$short" "$html" "$long" "$long"; do
      curl -s --max-time 60 -H 'Content-Type: application/json' -d "{\"filepath\": \"$file\", \"mode\": \"fast\"}" \
        "http://127.0.0.1:$port/marker" > /dev/null &
    done
    sleep "$(( $1 % 4 )).$(( $1 % 10 ))"
    stop $id; got=$?
    [[ $got == 130 ]] || echo "$name${late:+ with late_unload}: exit code $got, not 130"
  done
}
round() { # number
  local o=$out/$1; mkdir -p "$o"
  want 0 "threads-$1" env PARITY_JOBS=6 "$PROGRAMS/parity" pdftext "$out/few" "$o/threads"
  want 0 "html-$1" "$PROGRAMS/marker_single" "$html" --mode no_ocr --output_dir "$o/html"
  want 0 "single-$1" "$PROGRAMS/marker_single" "$short" --mode fast --output_dir "$o/single"
  want 0 "one-worker-$1" "$PROGRAMS/marker" "$out/few" --mode no_ocr --workers 1 --output_dir "$o/one"
  want 0 "workers-$1" "$PROGRAMS/marker" "$out/few" --mode no_ocr --workers 3 --output_dir "$o/three"
  interrupt "0.$1" "stop-single-$1" "$PROGRAMS/marker_single" "$long" --mode fast --output_dir "$o/stop"
  interrupt "1.$1" "stop-later-$1" "$PROGRAMS/marker_single" "$long" --mode fast --output_dir "$o/stop"
  interrupt "0.$1" "stop-marker-$1" "$PROGRAMS/marker" "$D/bench/docs" --mode fast --workers 2 --output_dir "$o/stop"
  served "$1"
}
for ((i = 1; i <= rounds; i++)); do
  while (( $(jobs -rp | wc -l) >= ${LANES:-3} )); do wait -n; done
  round $i > "$out/$i.txt" 2> /dev/null &
done
wait
cat "$out"/*.txt | sort > "$out/result"
[[ $(ls "$out"/*.txt | wc -l) == "$rounds" ]] || verdict 1
echo "$rounds rounds of 8 commands and a server, $(wc -l < "$out/result") of them ended wrongly"
[[ -s $out/result ]] && { head -20 "$out/result"; verdict 1; }
verdict 0
