"""tools/gen_licenses.py <site-packages> <Python LICENSE.txt>

Collects the licence texts that THIRD_PARTY.md refers to in licenses/: those of
the Python packages that the port follows, and those of the Rust crates that are
compiled into the programs.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).parent.parent
OUT = ROOT / "licenses"
PACKAGES = """anthropic beautifulsoup4 click cssselect2 fastapi filetype ftfy google_auth google_genai
huggingface_hub indra_ocr mammoth markdown2 markdownify marker_pdf numpy openai opencv_python_headless openpyxl
pdftext pillow pydantic pydantic_settings pydyf pyphen pypdfium2 python_dotenv python_pptx rapidfuzz scikit_learn
surya_ocr tinycss2 tinyhtml5 weasyprint webencodings""".split()
FILE = re.compile(r"(licen[cs]e|copying|notice|copyright|unlicense)", re.I)


def texts(folder, files):
    return "\n\n".join(f"---- {f.relative_to(folder)}\n\n{f.read_text(errors='replace').strip()}" for f in files)


def packages(site):
    for name in PACKAGES:
        info = next(site.glob(f"{name}-*.dist-info"), None)
        if info is None:
            sys.exit(f"{name} is not in {site}")
        files = sorted(f for f in info.rglob("*") if f.is_file() and (FILE.search(f.name) or f.parent.name == "LICENSES"))
        # PDFium's own are in the package that brings the library.
        files = [f for f in files if "BUILD_LICENSES" not in f.parts]
        (OUT / f"{info.name.removesuffix('.dist-info')}.txt").write_text(texts(info, files) + "\n")


def crates():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", "x86_64-unknown-linux-gnu"],
        cwd=ROOT, capture_output=True, text=True, check=True).stdout
    found = {}
    data = json.loads(out)
    used = {node["id"] for node in data["resolve"]["nodes"]}
    names = []
    for package in data["packages"]:
        if package["source"] is None or package["id"] not in used:
            continue
        folder = Path(package["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file() and FILE.match(f.name))
        # Some keep only the licence of the library in them, next to its source.
        files = files or sorted(f for f in folder.rglob("*") if f.is_file() and FILE.match(f.name) and f.suffix != ".rs")
        label = f"{package['name']} {package['version']} ({package['license']})"
        names.append(label if files else f"{label}: no licence file in the package")
        for file in files:
            found.setdefault(file.read_text(errors="replace").strip(), []).append(label)
    parts = ["Rust crates in the programs:\n\n" + "\n".join(sorted(names))]
    for text, users in sorted(found.items(), key=lambda t: t[1]):
        parts.append("=" * 80 + "\n" + "\n".join(sorted(set(users))) + "\n\n" + text)
    (OUT / "rust-crates.txt").write_text("\n\n".join(parts) + "\n")


OUT.mkdir(exist_ok=True)
packages(Path(sys.argv[1]))
(OUT / "cpython-3.12.txt").write_text(Path(sys.argv[2]).read_text())
crates()
