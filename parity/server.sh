#!/usr/bin/env bash
# parity/server.sh: send the same requests to Marker's HTTP server and to the
# port's, and compare the answers. Python's server needs FastAPI, which is in
# $MARKER_RS_DATA/envs/server-extra.
source "$(dirname "$0")/common.sh"
work=$D/tmp/server port=$((8300 + RANDOM % 100))
export HOME=$D/home TORCH_DEVICE=cpu MARKER_ALLOWED_DIR=$work/in MARKER_MAX_UPLOAD_BYTES=3000000
rm -rf "$work"; mkdir -p "$work"/{in,py,rs}
cp $(ls "$D"/bench/sub10/*.pdf | head -4) "$work/in"; echo "no pdf" > "$work/in/broken.pdf"; ln -s /etc/hostname "$work/in/link.pdf"
(cd "$work/py" && PYTHONPATH=$D/envs/server-extra exec nice "$PY" -c "from marker.scripts.server import server_cli; server_cli()" --port "$port" > ../py.log 2>&1) &
python=$!
(cd "$work/rs" && exec nice "$PROGRAMS/marker_server" --port $((port + 100)) > ../rs.log 2>&1) &
rust=$!
trap 'kill $python $rust 2> /dev/null' EXIT
for p in $port $((port + 100)); do
  until curl -sf "http://127.0.0.1:$p/info" > /dev/null; do
    { kill -0 $python && kill -0 $rust; } 2> /dev/null || { echo "a server stopped"; verdict 1; }
    sleep 0.5
  done
done
"$PY" "$here/server.py" "http://127.0.0.1:$port" "http://127.0.0.1:$((port + 100))" "$work/in"
verdict $?
