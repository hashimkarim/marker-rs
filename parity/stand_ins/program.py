"""Stands in for docker, podman, llama-server, llama-cli and mlx_vlm.server.

Every call is noted in $STAND_IN/calls. The servers are parity/surya_server.py,
so the same question gets the same made-up answer. $STAND_IN_TROUBLE makes a
program `fail` at once or lets the server `die` after its start.
"""

import hashlib
import json
import os
import re
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
FOLDER, TROUBLE = Path(os.environ["STAND_IN"]), os.environ.get("STAND_IN_TROUBLE", "")


def server(port: str) -> list[str]:
    return [sys.executable, str(HERE.parent / "surya_server.py"), port, str(FOLDER / "answers.sqlite")]


def container(args: list[str]) -> None:
    name = args[args.index("--name") + 1] if "--name" in args else args[-1]
    note = FOLDER / name
    if args[0] == "run":
        if TROUBLE == "fail":
            sys.exit("could not select device driver")
        if TROUBLE != "die":
            port = args[args.index("-p") + 1].split(":")[-2]
            quiet = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
            note.write_text(str(subprocess.Popen(server(port), start_new_session=True, **quiet).pid))
            # How often a side asks whether the container runs depends on how
            # fast the server is, so it is up before anyone can ask. The case
            # in which it dies has those questions.
            for _ in range(600):
                with socket.socket() as s:
                    if s.connect_ex(("127.0.0.1", int(port))) == 0:
                        break
                time.sleep(0.1)
        print("0123456789abcdef")
    elif args[0] == "inspect":
        print("true" if note.exists() else "false")
    elif args[0] == "logs":
        print("loading the model")
        print("out of memory", file=sys.stderr)
    elif args[0] == "stop":
        os.kill(int(note.read_text()), signal.SIGTERM)
        note.unlink()


def conversation() -> None:
    """llama-cli: a turn for each image, with everything it shows."""
    from PIL import Image

    sys.path.insert(0, str(HERE.parent))
    from surya_server import made_up

    if TROUBLE == "fail":
        sys.exit("no model")
    image = None
    print("build: 1\n\navailable commands:\n  /exit\n")
    for line in sys.stdin.read().splitlines():
        if line.startswith("/image "):
            image = Path(line.removeprefix("/image "))
            print(f"\n> {line}\n\nLoaded media from '{image}'")
        elif line == "/clear":
            print(f"\n> {line}\n\nChat history cleared.")
        elif line == "/exit":
            break
        else:
            pixels = Image.open(image)
            key = hashlib.sha256(line.encode() + str(pixels.size).encode() + pixels.tobytes()).hexdigest()
            note({"prompt": line, "image": key})
            answer = made_up(line, key)
            text = answer if isinstance(answer, str) else "" if isinstance(answer, int) else answer[0]
            print(f"\n> {line}\n\n|\b-\b\\\b{text}\n\n[ Prompt: 9.0 t/s | Generation: 9.0 t/s ]")


def note(value: object) -> None:
    with open(FOLDER / "calls", "a") as f:
        f.write(json.dumps(value, ensure_ascii=False) + "\n")


def main(program: str, args: list[str]) -> None:
    text = json.dumps([program, *args], ensure_ascii=False)
    port = re.search(r'"--port", "(\d+)"|:(\d+):8000', text)
    note(json.loads(text.replace(next(filter(None, port.groups())), "PORT") if port else text))
    if program in ("docker", "podman"):
        container(args)
    elif program == "llama-cli":
        conversation()
    elif TROUBLE:
        sys.exit("cannot load the model")
    else:
        os.execv(sys.executable, server(args[args.index("--port") + 1]))


if __name__ == "__main__":
    main(Path(sys.argv[0]).name, sys.argv[1:])
