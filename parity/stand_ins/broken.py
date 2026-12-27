"""One of the port's programs with a fault, for parity/selftest.sh.

    broken.py <program> [argument ...]

Runs the real program from $REAL and then does to its input, its output or its
answers what $FAULT names. It notes in $APPLIED that it did; a fault that was
never applied proves nothing.
"""

import http.server
import json
import math
import os
import signal
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

FAULT, REAL = os.environ["FAULT"], Path(os.environ["REAL"])


def done():
    Path(os.environ["APPLIED"]).touch()


def crash():
    done()
    signal.signal(signal.SIGABRT, signal.SIG_DFL)
    os.kill(os.getpid(), signal.SIGABRT)


def alter(value):
    """The value with the fault at the first place that has one, else None."""
    if FAULT == "glyph":  # the width of a glyph in a font, one unit more
        font = bytearray.fromhex(value["fonts"][0]) if value.get("fonts") else b""
        for i in range(struct.unpack_from(">H", font, 4)[0] if font else 0):
            name, _, start, size = struct.unpack_from(">4s3I", font, 12 + 16 * i)
            if name == b"hmtx":
                font[start + 5] ^= 1
                value["fonts"][0] = font.hex()
                return value
        return None
    if isinstance(value, float):
        if FAULT == "kind" and value.is_integer():
            return int(value)
        if FAULT == "sign" and value == 0:
            return -value
        if FAULT == "bit":
            return math.nextafter(value, math.inf)
    elif isinstance(value, int) and not isinstance(value, bool):
        if FAULT == "kind":
            return float(value)
    elif isinstance(value, str):
        if FAULT == "text":
            return value + " "
    elif isinstance(value, dict) and FAULT == "order" and len(value) > 1:
        return dict(reversed(value.items()))
    elif isinstance(value, (dict, list)):
        for key, part in value.items() if isinstance(value, dict) else enumerate(value):
            new = alter(part)
            if new is not None:
                value[key] = new
                return value
    return None


def alter_file(path):
    if path.suffix == ".json":
        new = alter(json.loads(path.read_text()))
        if new is None:
            return False
        path.write_text(json.dumps(new, ensure_ascii=False))
    elif FAULT == "text":
        path.write_text(path.read_text() + " ")
    else:
        return False
    return True


def alter_folder(folder):
    files = sorted(p for p in folder.rglob("*") if p.suffix in (".json", ".md", ".html"))
    if FAULT == "extra":
        (files[0].parent / "extra.json").write_text("{}")
    elif FAULT == "missing":
        files[0].unlink()
    elif not any(map(alter_file, files)):
        return
    done()


def cases(kind, data):
    """The input of `parity ops` or `parity calls` with another last answer."""
    if FAULT == "missing":  # as if the port stopped before the end
        if kind == "calls":
            return done() or data[: data.rstrip(b"\n").rindex(b"\n") + 1]
        starts, at = [], 0
        while at < len(data):
            starts.append(at)
            size, = struct.unpack_from("<I", data, at)
            head = json.loads(data[at + 4 : at + 4 + size])
            at += 4 + size + sum(math.prod(shape) * int(dtype[2:]) for dtype, shape in head["arrays"])
        return done() or data[: starts[-1]]
    if kind == "ops":
        if FAULT == "bit":
            return done() or data[:-1] + bytes([data[-1] ^ 1])
        return data
    lines = data.decode().splitlines()
    for i in reversed(range(len(lines))):
        case = json.loads(lines[i])
        if case["fn"] != "help" and (new := alter(case["out"])) is not None:
            lines[i] = json.dumps(case | {"out": new})
            done()
            break
    return "\n".join(lines).encode()


def pass_on_ctrl_c(real):
    """Ctrl-C ends the real program, and this one with the same code."""
    def catches():
        try:
            status = Path(f"/proc/{real.pid}/status").read_text()
        except OSError:
            return True
        return "SigCgt:" not in status or "State:\tZ" in status or int(status.split("SigCgt:")[1].split()[0], 16) >> signal.SIGINT - 1 & 1

    def stop(*_):
        while not catches():
            time.sleep(0.01)
        # `real` may be waiting already, and would wait for itself.
        os.kill(real.pid, signal.SIGINT)
        os._exit(os.waitstatus_to_exitcode(os.waitpid(real.pid, 0)[1]) % 256)

    signal.signal(signal.SIGINT, stop)


def serve(args):
    """The server behind another one that alters an answer."""
    port = int(args[args.index("--port") + 1])
    real = subprocess.Popen([REAL / "marker_server", "--port", str(port + 1000)])
    signal.signal(signal.SIGTERM, lambda *_: (real.terminate(), os._exit(0)))
    pass_on_ctrl_c(real)

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def answer(self):
            size = int(self.headers.get("Content-Length") or 0)
            headers = {k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection", "content-length")}
            request = urllib.request.Request(f"http://127.0.0.1:{port + 1000}{self.path}", self.rfile.read(size) if size else None, headers, method=self.command)
            # urllib adds a type of its own
            if size and not self.headers.get("Content-Type"):
                request.add_unredirected_header("Content-type", "")
            try:
                got = urllib.request.urlopen(request)
            except urllib.error.HTTPError as e:
                got = e
            except OSError:
                return self.close_connection or setattr(self, "close_connection", True)
            data, kind = got.read(), got.headers.get("Content-Type")
            if kind == "application/json" and self.path == "/marker" and got.status == 200 and not Path(os.environ["APPLIED"]).exists():
                new = alter(json.loads(data))
                if new is not None:
                    data = json.dumps(new, ensure_ascii=False, separators=(",", ":")).encode()
                    done()
            self.send_response(got.status)
            if kind:
                self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        do_GET = do_POST = do_DELETE = answer

        def log_message(self, *_):
            pass

    http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()


def main():
    program, *args = sys.argv[1:]
    if FAULT == "crash":
        crash()
    if FAULT == "silent":  # stops at once and says that all is well
        done()
        return
    if program == "marker_server":
        return serve(args)
    given = cases(args[0], sys.stdin.buffer.read()) if args[0] in ("ops", "calls") else None
    real = subprocess.Popen([REAL / program, *args], stdin=None if given is None else subprocess.PIPE)
    pass_on_ctrl_c(real)
    real.communicate(given)
    code = real.returncode
    if FAULT == "late":
        crash()
    if code == 0 and given is None and FAULT != "none":
        folder = Path(args[2]) if program == "parity" else Path(args[args.index("--output_dir") + 1]) if "--output_dir" in args else Path.cwd()
        alter_folder(folder)
    sys.exit(code)


main()
