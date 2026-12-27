# What the parity scripts share. Source it from a script in this folder.
#
# A check passes only if the port ran to its end in this run, wrote one result
# for every file and nothing else, and every result is exactly Python's.
# parity/selftest.sh breaks the port in many ways and expects each script to
# notice.
set -uo pipefail
here=$(realpath "$(dirname "${BASH_SOURCE[0]}")")
source "$here/../env.sh"
D=$MARKER_RS_DATA
PY=$D/envs/marker/bin/python
# The folder with the port's programs. The self-test puts broken ones there.
PROGRAMS=${PARITY_PROGRAMS:-$D/target/release}
STAGES=$D/stages
# Pyphen's dictionaries, most of which may not be part of the program.
export MARKER_HYPHENATION_DIR=$D/ref/pyphen/dictionaries
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)

# A port that nobody uses, nor the one 1000 above, which the self-test needs.
free_port() {
  python3 -c '
import socket
while True:
    with socket.socket() as a, socket.socket() as b:
        a.bind(("127.0.0.1", 0))
        port = a.getsockname()[1]
        try:
            b.bind(("127.0.0.1", port + 1000))
        except (OSError, OverflowError):
            continue
        break
print(port)'
}

corpus_dir() { # name
  if [[ $1 == olmocr ]]; then echo "$D/bench/olmocr/pdfs"
  elif [[ -d $D/bench/office/$1 ]]; then echo "$D/bench/office/$1"
  else echo "$D/bench/$1"; fi
}

corpus_name() { # folder
  [[ $(realpath "$1") == "$(realpath "$D/bench/olmocr/pdfs")" ]] && echo olmocr || basename "$1"
}

# Python's results, if they are not there or REF=1. A run that fails leaves
# nothing behind that a later run could take for complete.
reference() { # stage corpus-dir reference-dir
  [[ ${REF:-0} == 1 || ! -d $3 ]] || return 0
  rm -rf "$3.new"
  nice "$PY" -W ignore "$here/reference.py" "$1" "$2" "$3.new" || { echo "FAIL: Python stopped"; return 1; }
  rm -rf "$3"; mv "$3.new" "$3"
}

# The port's results, always new.
port() { # stage corpus-dir output-dir
  local code
  rm -rf "$3"; mkdir -p "$3"
  nice "$PROGRAMS/parity" "$1" "$2" "$3"; code=$?
  (( code == 0 )) || { echo "FAIL: the port stopped with exit code $code"; return 1; }
}

compare() { # corpus-dir reference-dir port-dir [compare.py options]
  python3 "$here/compare.py" --corpus "$1" "$2" "$3" "${@:4}"
}

# Both sides and the comparison. PDFium's answers can depend on the documents
# that a process opened before, so documents that differ are repeated on both
# sides, each in a process of its own, and have to be equal then.
check() { # stage corpus-dir reference-dir port-dir [compare.py options]
  reference "$1" "$2" "$3" && port "$1" "$2" "$4" && check_again "$@"
}
check_again() { # the same, with results that are there
  local stage=$1 corpus=$2 ref=$3 out=$4 list=$4.differing alone=$4.alone name count file
  shift 4
  rm -f "$list"
  compare "$corpus" "$ref" "$out" --differing "$list" "$@" && return 0
  [[ -f $list ]] || return 1  # it is not only that results differ
  count=$(wc -l < "$list")
  (( count > 0 && count <= ${ALONE_MAX:-20} )) || return 1
  echo "-- those $count in processes of their own"
  rm -rf "$alone"
  while read -r name; do
    file=${name%.json}; [[ -e $corpus/$file ]] || file+=.pdf
    mkdir -p "$(dirname "$alone/in/$file")"
    ln -s "$(realpath "$corpus/$file")" "$alone/in/$file"
  done < "$list"
  PARITY_ALONE=1 REF=1 reference "$stage" "$alone/in" "$alone/ref" 2> /dev/null || return 1
  PARITY_ALONE=1 port "$stage" "$alone/in" "$alone/rs" || return 1
  compare "$alone/in" "$alone/ref" "$alone/rs"
}

# Like `check`, with a stand-in server that keeps what it is asked: both sides
# have to ask the same.
with_questions() { # server-url stage corpus-dir reference-dir port-dir
  local url=$1 stage=$2 in=$3 ref=$4 rs=$5 ask="curl -sf $1/questions"
  $ask > /dev/null || return 1
  if [[ ${REF:-0} == 1 || ! -d $ref ]]; then
    rm -f "$ref.questions"
    REF=1 reference "$stage" "$in" "$ref" || return 1
    $ask | sed "s/${url#http://}/server/g" > "$ref.questions" || return 1
  fi
  rm -f "$rs.questions"
  port "$stage" "$in" "$rs" || return 1
  $ask | sed "s/${url#http://}/server/g" > "$rs.questions" || return 1
  local status=0
  REF=0 check_again "$stage" "$in" "$ref" "$rs" || status=1
  python3 "$here/questions.py" "$ref.questions" "$rs.questions" || status=1
  return $status
}

# The last line of a script: what a reader or CI looks at.
verdict() { # status
  if (( $1 == 0 )); then echo "PASS"; else echo "FAIL"; fi
  exit "$1"
}
