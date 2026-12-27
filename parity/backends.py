"""parity/backends.py [case ...]: how Marker and the port start, use and stop
the programs that run Surya's model. The programs are stand-ins. Compared are
their arguments, the questions, the output files, the exit codes and what
Surya logs.
"""

import json
import os
import re
import shutil
import signal
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = Path(os.environ["MARKER_RS_DATA"])
PROGRAMS = Path(os.environ.get("PARITY_PROGRAMS", DATA / "target/release"))
WORK = DATA / "tmp/backends"
FILE = next((DATA / "bench/sub10").glob("*.pdf"))
MODEL = "datalab-to/surya-ocr-2.5"
VLLM, LLAMA, MLX = ({"SURYA_INFERENCE_BACKEND": name} for name in ("vllm", "llamacpp", "mlx"))
PODMAN = VLLM | {"SURYA_CONTAINER_RUNTIME": "podman"}
CASES = {
    "docker": VLLM,
    "docker with options": VLLM
    | {"VLLM_GPUS": "0,1", "VLLM_GPU_TYPE": "h100", "VLLM_EXTRA_ARGS": "--seed 1 --name 'a \"b' c\\ d", "VLLM_DTYPE": "float16"}
    | {"VLLM_ENABLE_MTP": "false", "VLLM_GPU_MEMORY_UTILIZATION": "0.5", "VLLM_DOCKER_IMAGE": "my/vllm:1"}
    | {"DOCKER_HF_CACHE_PATH": "/some/cache", "SURYA_STOP_TOKEN_IDS": "5, 6,", "SURYA_INFERENCE_PARALLEL": "3"},
    "docker fails": VLLM | {"STAND_IN_TROUBLE": "fail"},
    "docker dies": VLLM | {"STAND_IN_TROUBLE": "die"},
    "unknown card": VLLM | {"VLLM_GPU_TYPE": "abacus"},
    "podman": PODMAN | {"VLLM_GPUS": "all"},
    "podman with two cards": PODMAN | {"VLLM_GPUS": "0, 1", "VLLM_MTP_TOKENS": "4"},
    "no container program": VLLM | {"SURYA_CONTAINER_RUNTIME": "none-such"},
    "llama-server": LLAMA,
    "llama-server with options": LLAMA
    | {"SURYA_INFERENCE_PARALLEL": "2", "SURYA_INFERENCE_CTX_SIZE": "20000", "LLAMA_CPP_NGL": "0"}
    | {"LLAMA_CPP_NO_MMPROJ_OFFLOAD": "true", "LLAMA_CPP_SPECIAL": "false", "LLAMA_CPP_EXTRA_ARGS": "-t 4 --mlock"}
    | {"SURYA_GGUF_LOCAL_MODEL_PATH": "/m.gguf", "SURYA_GGUF_LOCAL_MMPROJ_PATH": "/p.gguf", "SURYA_STOP_STRINGS": "END,,X"},
    "llama-server dies": LLAMA | {"STAND_IN_TROUBLE": "die"},
    "llama-server missing": LLAMA | {"LLAMA_CPP_BINARY": "none-such"},
    "llama-server stays": LLAMA | {"twice": "--keep_server"},
    "llama-server with another model": LLAMA | {"twice": "--keep_server", "then": {"SURYA_MODEL_CHECKPOINT": "me/other"}},
    "no start": LLAMA | {"SURYA_INFERENCE_AUTOSTART": "false"},
    "llama-cli": LLAMA | {"blocked": "1"},
    "llama-cli with options": LLAMA | {"blocked": "1", "LLAMA_CPP_NO_MMPROJ_OFFLOAD": "1", "LLAMA_CPP_SPECIAL": "0"},
    "llama-cli fails": LLAMA | {"blocked": "1", "STAND_IN_TROUBLE": "fail"},
    "mlx": MLX | {"SURYA_MLX_MODEL": MODEL, "MLX_VLM_EXTRA_ARGS": "--x 'y z'", "SURYA_STOP_STRINGS": "END"},
    "mlx dies": MLX | {"SURYA_MLX_MODEL": MODEL, "STAND_IN_TROUBLE": "die"},
    "mlx without a model": MLX,
    "nothing at the address": VLLM | {"SURYA_INFERENCE_URL": "http://127.0.0.1:9/v1/"},
}

# Marker leaves Surya's log off; here it shows what both sides do.
PYTHON = """
from surya.logging import configure_logging
configure_logging()
from marker.scripts.convert_single import convert_single_cli
convert_single_cli()
"""


def prepare() -> dict[str, str]:
    shutil.rmtree(WORK, ignore_errors=True)
    programs = WORK / "bin"
    programs.mkdir(parents=True)
    python = DATA / "envs/marker/bin/python"
    for name in ("docker", "podman", "llama-server", "llama-cli"):
        (programs / name).write_text(f'#!/bin/sh\nexec -a {name} {python} -c "import sys; sys.executable = \'{python}\'; '
                                     f'sys.path.insert(0, \'{HERE}/stand_ins\'); import program; program.main(\'{name}\', sys.argv[1:])" "$@"\n')
        (programs / name).chmod(0o755)
    # A link would lose the environment's packages.
    (programs / "python3").write_text(f'#!/bin/sh\nexec {python} "$@"\n')
    (programs / "python3").chmod(0o755)
    module = WORK / "modules/mlx_vlm"
    module.mkdir(parents=True)
    (module / "__init__.py").touch()
    (module / "server.py").write_text(f"import sys\nsys.path.insert(0, '{HERE}/stand_ins')\nimport program\nprogram.main('mlx', sys.argv[1:])\n")
    blocked = WORK / "blocked.so"
    subprocess.run(["gcc", "-shared", "-fPIC", "-o", blocked, HERE / "stand_ins/blocked.c"], check=True)
    models = next((DATA / "hf/hub/models--datalab-to--indra-ocr/snapshots").iterdir())
    return {
        **{k: v for k, v in os.environ.items() if not k.startswith(("SURYA_", "VLLM_", "LLAMA_"))},
        "PATH": f"{programs}:{os.environ['PATH']}",
        "PYTHONPATH": str(WORK / "modules"),
        "INDRA_OCR_MODEL_DIR": str(models),
        "DISABLE_TQDM": "1",
    }


def tidy(text: str, side: Path) -> str:
    """Without what differs from run to run: ports, processes, folders."""
    text = text.replace(str(side), "SIDE").replace(str(DATA / "envs/marker/bin/python"), "python3").replace(f"{WORK}/bin/", "")
    text = re.sub(r"(port |127\.0\.0\.1:|surya-vllm-|--port )\d{4,5}", r"\1PORT", text)
    text = re.sub(r"(pid |cleanup_id=')\d+", r"\1PID", text)
    # Python does not wait for its child, so it always takes it for alive and
    # says after ten seconds that it killed it.
    text = text.replace("Force-killed", "Stopped")
    return re.sub(r"cli_batch_\w+", "BATCH", text)


def run(side: str, program: list, name: str, base: dict[str, str]) -> dict[str, str]:
    case = dict(CASES[name])
    folder = WORK / side / name.replace(" ", "-")
    (folder / "home").mkdir(parents=True)
    env = {**base, "HOME": str(folder / "home"), "STAND_IN": str(folder)}
    env |= {k: v for k, v in case.items() if k.isupper()}
    if "blocked" in case:
        env["LD_PRELOAD"] = str(WORK / "blocked.so")
    shown = {}
    command = [*program, FILE, "--mode", "vllm", "--output_format", "json", "--output_dir", folder / "out"]
    turns = [[case["twice"]], []] if "twice" in case else [[]]
    for i, more in enumerate(turns):
        ran = subprocess.run([*command, *more], env=env, capture_output=True, text=True, timeout=300)
        logged = [line.split("] ", 1)[1] for line in ran.stderr.splitlines() if "] surya: " in line]
        shown[f"exit code {i}"] = str(ran.returncode)
        shown[f"log {i}"] = tidy("\n".join(logged), folder)
        shown[f"notes {i}"] = " ".join(sorted(p.name for p in (folder / "home/.cache/datalab/surya").glob("*.json")))
        said = re.findall(r"^(?:Error|[\w.]+Error): (.*)", ran.stderr, re.M)
        shown[f"error {i}"] = tidy("\n".join(said[-1:]), folder)
        env |= case.get("then", {})
    for note in (folder / "home/.cache/datalab/surya").glob("*.json"):
        value = json.loads(note.read_text())
        shown["note"] = tidy(json.dumps(value | {"port": 0, "pid": 0, "cleanup_id": 0}), folder)
        os.kill(value["pid"], signal.SIGTERM)
    calls = folder / "calls"
    shown["calls"] = tidy(calls.read_text(), folder) if calls.exists() else "none"
    for path in sorted((folder / "out").rglob("*")):
        if path.is_file():
            shown[path.name] = str(path.read_bytes()) if path.suffix != ".json" else path.read_text()
    return shown


def main() -> None:
    base, bad = prepare(), 0
    for name in sys.argv[1:] or CASES:
        python = run("python", [DATA / "envs/marker/bin/python", "-c", PYTHON], name, base)
        rust = run("rust", [PROGRAMS / "marker_single"], name, base)
        different = [k for k in python | rust if python.get(k) != rust.get(k)]
        print(f"{name}: {'DIFFERENT' if different else f'equal, {len(python)} things'}", flush=True)
        for k in different:
            print(f"  {k}\n    Python: {str(python.get(k))[:1500]}\n    Rust:   {str(rust.get(k))[:1500]}")
        bad += bool(different)
    print("FAIL" if bad else "PASS")
    sys.exit(bad > 0)


main()
