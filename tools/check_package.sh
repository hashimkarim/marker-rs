#!/usr/bin/env bash
# tools/check_package.sh <archive> <files> <out> [no-pango]: unpacks a package
# into a folder whose name has spaces and letters of several scripts, and uses
# its programs as a user without Rust, Python or any setup would: one file, a
# folder, the server, and --cpu_limit. The outputs stay in <out>, to compare
# them with another system's (parity/systems.py). With `no-pango`, for a system
# that does not have it, only checks that files that need it say so and stop
# nothing else.
set -euo pipefail
absolute() { [[ $1 == /* ]] && echo "$1" || echo "$PWD/$1"; }
archive=$(absolute "$1") files=$(absolute "$2") out=$(absolute "$3") only=${4:-}
sample=$(cd "$(dirname "$0")" && pwd)/sample.pdf
reports=$(cd "$(dirname "$0")" && pwd)/reports.sh
mkdir -p "$out"
work=$(mktemp -d)
odd="$work/Über uns, 日本語 Ж"
mkdir -p "$odd/temporary" "$odd/input"
cd "$odd"
exe= native=printf\ %s
clean=(env -i HOME="$odd" TMPDIR="$odd/temporary" PATH=/none)
if [[ $archive == *.zip ]]; then
  exe=.exe native='cygpath -w'
  folder=$(cygpath -w "$odd")
  clean=(env -i USERPROFILE="$folder" LOCALAPPDATA="$folder" APPDATA="$folder" TEMP="$folder\\temporary"
    TMP="$folder\\temporary" SYSTEMROOT="$SYSTEMROOT" PATH=/c/Windows/System32)
  /c/Windows/System32/tar.exe -xf "$(cygpath -w "$archive")"
else
  tar xzf "$archive"
fi
[[ -z ${FONTCONFIG_FILE:-} ]] || clean+=(FONTCONFIG_FILE="$FONTCONFIG_FILE")
if [[ -d ${MODELS:-} ]]; then clean+=(INDRA_OCR_MODEL_DIR="$($native "$MODELS")"); fi
run() { local name=$1; shift; "${clean[@]}" "./marker-rs/$name$exe" "$@"; }
fail() { echo "FAIL: $*"; exit 1; }

echo "== one file"
cp "$sample" "input/Prüfung für 文書.pdf"
run marker_single "input/Prüfung für 文書.pdf" --mode fast --output_dir "Ausgabe Ω"
grep -q 'A page to try' "Ausgabe Ω/Prüfung für 文書/Prüfung für 文書.md" || fail "the text is not there"
run marker_single "input/Prüfung für 文書.pdf" --mode no_ocr --stdout > stdout.txt
grep -q 'A page to try' stdout.txt || fail "the text is not in the output"

if [[ $only == no-pango ]]; then
  echo "== without Pango"
  cp "$files"/*.docx input/
  if run marker_single input/*.docx --mode no_ocr --output_dir none 2> log.txt; then fail "Pango is there"; fi
  cat log.txt
  grep -qi pango log.txt || fail "the message does not name Pango"
  run marker input --mode no_ocr --output_dir none 2> log.txt | tee stdout.txt
  grep -q 'Converted 1 file(s).*1 failed' stdout.txt || { cat log.txt; fail "the PDF was not converted"; }
  echo PASS
  exit
fi

echo "== a folder"
rm input/*
cp "$files"/* input/
for mode in no_ocr fast; do
  for format in markdown json; do
    run marker input --mode $mode --output_format $format --output_dir "$out/$mode/$format" 2> log.txt | tee stdout.txt
    grep -q "Converted $(ls input | wc -l | tr -d ' ') file(s)" stdout.txt || { cat log.txt; fail "not all files were converted"; }
    if grep failed stdout.txt; then cat log.txt; fail "some files were not converted"; fi
  done
done

echo "== the server"
start=("./marker-rs/marker_server$exe")
if [[ $exe ]]; then
  # Windows sends the signal of Ctrl-C to a console, not to a process. A group
  # of processes can be sent the one of Ctrl-Break, which programs get alike.
  cat > start.py <<'E'
import os, signal, subprocess, sys, time
server = subprocess.Popen(sys.argv[1:], creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
while not os.path.exists("stop") and server.poll() is None:
    time.sleep(0.1)
if server.poll() is None:
    server.send_signal(signal.CTRL_BREAK_EVENT)
sys.exit(server.wait(20))
E
  start=("$(command -v python)" start.py "${start[@]}")
fi
"${clean[@]}" "${start[@]}" --port 8765 > server.txt 2>&1 &
server=$!
for _ in $(seq 100); do curl -sf -m 60 http://127.0.0.1:8765/info > /dev/null && break; sleep 0.2; done
curl -sf -m 60 http://127.0.0.1:8765/info || { cat server.txt; fail "the server does not answer"; }
echo
for mode in no_ocr fast; do
  curl -sf -m 60 -F "file=@$sample" -F mode=$mode http://127.0.0.1:8765/marker/upload | tee answer.json
  grep -q 'A page to try' answer.json || { cat server.txt; fail "the server did not convert"; }
  echo
done
[[ -z $(ls uploads) ]] || fail "uploads are left"
# Like Ctrl-C.
if [[ $exe ]]; then touch stop; else kill -INT $server; fi
state=0
wait $server || state=$?
((state == 130)) || { cat server.txt; fail "the server ended with $state"; }

echo "== --cpu_limit"
used() { # percent of one processor that a command took
  local TIMEFORMAT='%R %U %S'
  set -- "./marker-rs/marker_single$exe" input/resnet.pdf --mode fast --output_dir limit "$@"
  if [[ $exe ]]; then # Git Bash sees no times of other programs
    "${clean[@]}" "$(command -v python)" times.py "$@"
  else
    { time "${clean[@]}" "$@" 2> /dev/null; } 2>&1
  fi | awk '{print int(100 * ($2 + $3) / $1), $1}'
}
cat > times.py <<'E'
import ctypes, subprocess, sys, time
start = time.time()
one = subprocess.Popen(sys.argv[1:], stderr=subprocess.DEVNULL)
assert one.wait() == 0
seconds = time.time() - start
times = [ctypes.c_uint64() for _ in range(4)]
assert ctypes.windll.kernel32.GetProcessTimes(ctypes.c_void_p(int(one._handle)), *map(ctypes.byref, times))
print(seconds, times[3].value / 1e7, times[2].value / 1e7)
E
read -r all seconds < <(used)
echo "without: $all% of a processor, $seconds s"
read -r some seconds < <(used --cpu_limit 25)
echo "with 25: $some% of a processor, $seconds s"
processors=$(getconf _NPROCESSORS_ONLN)
allowed=$((processors / 4 > 1 ? processors / 4 : 1))
((some <= allowed * 110 && some < all)) || fail "more than $allowed of $processors processors"
diff limit/resnet/resnet.md "$out/fast/markdown/resnet/resnet.md" || fail "the limit changes the output"

echo "== what is left"
"$reports" "$odd" || fail "ONNX Runtime keeps reports"
[[ -z $(ls temporary) ]] || { ls -R temporary; fail "temporary files are left"; }
echo PASS
