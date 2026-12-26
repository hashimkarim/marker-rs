#!/usr/bin/env bash
# parity/server.sh: send the same requests to Marker's HTTP server and to the
# port's, and compare the answers. Python's server needs FastAPI, which is in
# $MARKER_RS_DATA/envs/server-extra.
set -uo pipefail
here=$(realpath "$(dirname "$0")"); source "$here/../env.sh"
D=$MARKER_RS_DATA work=$D/tmp/server port=$((8300 + RANDOM % 100)) py=$D/envs/marker/bin/python
export HOME=$D/home TORCH_DEVICE=cpu MARKER_ALLOWED_DIR=$work/in MARKER_MAX_UPLOAD_BYTES=3000000
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
rm -rf "$work"; mkdir -p "$work"/{in,py,rs}
cp $(ls "$D"/bench/sub10/*.pdf | head -4) "$work/in"; echo "no pdf" > "$work/in/broken.pdf"; ln -s /etc/hostname "$work/in/link.pdf"
(cd "$work/py" && PYTHONPATH=$D/envs/server-extra exec nice "$py" -c "from marker.scripts.server import server_cli; server_cli()" --port "$port" > ../py.log 2>&1) &
python=$!
(cd "$work/rs" && exec nice "$D/target/release/marker_server" --port $((port + 100)) > ../rs.log 2>&1) &
rust=$!
trap 'kill $python $rust 2> /dev/null' EXIT
for p in $port $((port + 100)); do
  until curl -sf "http://127.0.0.1:$p/info" > /dev/null; do kill -0 $python $rust || exit 1; sleep 0.5; done
done
"$py" "$here/server.py" "http://127.0.0.1:$port" "http://127.0.0.1:$((port + 100))" "$work/in"
