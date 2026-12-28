"""Send the same requests to two servers and compare the answers.

  python parity/server.py <reference-url> <port-url> <folder with PDFs>
"""
import base64
import json
import os
import re
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import requests

reference, port, folder = sys.argv[1], sys.argv[2], Path(sys.argv[3])
pdfs = sorted(p for p in folder.glob("*.pdf") if p.name not in ("broken.pdf", "link.pdf"))
one, two, three, four = pdfs
data = one.read_bytes()

cases = [("GET", path, {}) for path in ("/", "/info", "/docs", "/redoc", "/openapi.json", "/nothing", "/marker", "/upload")]
cases += [("POST", "/", {}), ("DELETE", "/marker/upload", {})]


def marker(**body):
    cases.append(("POST", "/marker", {"json": body}))


for path, options in [
    (one, {}), (two, {"output_format": "json"}), (three, {"output_format": "html", "paginate_output": 1}),
    (four, {"output_format": "chunks", "mode": "no_ocr"}), (one, {"mode": "auto", "keep_headers_footers": "yes"}),
    (two, {"disable_ocr": True, "page_range": "0"}), (three, {"mode": "fast", "force_ocr": "true", "ocr_backend": "indra"}),
    (one, {"page_range": "7"}), (one, {"page_range": "x"}), (one, {"strip_existing_ocr": 0.0, "page_range": None, "mode": None}),
]:
    marker(filepath=str(path), **options)
marker(filepath=str(folder / "broken.pdf"))
marker(filepath=str(folder / "link.pdf"))
marker(filepath=str(folder / "none.pdf"))
marker(filepath=str(folder / "none.txt"))
marker(filepath=str(folder / "sub" / ".." / one.name), mode="no_ocr")
marker(filepath="/etc/hosts")
marker(filepath=str(folder) + "x/a.pdf")
marker(filepath=None)
marker(filepath="")
marker()
marker(filepath=3, page_range=4, force_ocr="maybe", disable_ocr=2, use_llm=[], strip_existing_ocr=None, output_format="text", mode="quick", ocr_backend=1)
cases += [("POST", "/marker", kwargs) for kwargs in (
    {}, {"data": "{", "headers": {"Content-Type": "application/json"}}, {"json": [1]}, {"json": "x"}, {"json": 5},
    {"data": "null", "headers": {"Content-Type": "application/json"}},
    {"data": json.dumps({"filepath": None}), "headers": {"Content-Type": "text/plain"}},
    {"data": json.dumps({"filepath": None}), "headers": {"Content-Type": "application/x+json; charset=utf-8"}},
)]


def form(name="a b.pdf", content=data, **fields):
    files = {"file": (name, content)} if name is not None else {"other": ("x", b"y")}
    cases.append(("POST", "/marker/upload", {"files": files, "data": fields}))


form()
form(name="PAGE.PDF", mode="no_ocr", output_format="json", keep_headers_footers="on")
form(name="noextension", disable_ocr="1", page_range="0", paginate_output="t", output_format="")
form(name="dir/x.pdf", mode="", force_ocr="", ocr_backend="")
form(name="a.txt")
form(name="a.pdf", content=b"no pdf")
form(name="a.pdf", content=b"%PDF-" + b"0" * 3000000)
form(name=None)
form(name=None, mode="quick", use_llm="perhaps")
form(output_format="docx", ocr_backend="none", disable_ocr="2")
cases += [("POST", "/marker/upload", {"data": {"mode": "fast"}}), ("POST", "/marker/upload", {})]

for body, name in [(data, "document.pdf"), (data, "d%C3%A9j%C3%A0%20vu.pdf"), (data, None), (data, "x"), (data, "a/b.PDF"), (b"", "a.pdf"),
                   (b"text", "a.txt"), (b"text", "a.pdf"), (b"text", "b"), (b"0" * 3000001, "a.pdf")]:
    cases.append(("POST", "/upload", {"data": body, "headers": {"X-Filename": name} if name else {}}))
images = Path(os.environ["MARKER_RS_DATA"], "bench/images")
for name in ("900-frames.gif", "902-frames.tif", "912-wrong-name.jpg", "910-cut.jpg"):
    cases.append(("POST", "/upload", {"data": (images / name).read_bytes(), "headers": {"X-Filename": name}}))


def page(which, number, **options):
    cases.append(("PAGE", which, {"n": number, "opts": options}))


page(one, 0)
page(two, 0, mode="no_ocr", dpi=300)
page(three, 0, mode="fast", keep_headers_footers=True, dpi="96.7")
page(four, 0, mode="NO_OCR", furniture=1, force_ocr=True, dpi=10)
page(one, 0, dpi="x")
page(one, 0, mode="quick")
page(one, 9)
page(one, -1)
page(one, "0", dpi=0)
page(one, 0.5)
page(None, 0)
page(images / "912-wrong-name.jpg", 0, mode="fast")
page(images / "902-frames.tif", 1, mode="fast")
cases += [("POST", "/page", {"json": {"id": 5, "opts": 3}}), ("POST", "/page", {"json": {"id": "none", "n": True}})]


def ask(base, case):
    method, path, kwargs = case
    if method == "PAGE":
        did = "missing"
        if path is not None:
            did = requests.post(base + "/upload", data=path.read_bytes(), headers={"X-Filename": path.name}).json()["id"]
        method, path, kwargs = "POST", "/page", {"json": {"id": did, **kwargs}}
    answer = requests.request(method, base + path, timeout=600, **kwargs)
    kind = answer.headers.get("Content-Type")
    if not kind or not kind.startswith("application/json"):
        text = answer.text
        if (method, path) == ("GET", "/") and base == reference:
            # The port has a name and a picture of its own, not Datalab's, and no
            # advertisements. All else on the page is compared.
            logo = re.search('data:image/png;base64,([^"]+)', text)[1]
            icon = base64.b64encode((Path(__file__).parent.parent / "assets/icon.svg").read_bytes()).decode()
            for theirs, ours in json.loads((Path(__file__).parent / "viewer_page.json").read_text()):
                theirs, ours = theirs.replace("__LOGO__", logo), ours.replace("__LOGO__", icon)
                assert text.count(theirs) == 1, theirs[:100]
                text = text.replace(theirs, ours)
        return answer.status_code, kind, text
    value = answer.json()
    # How the JSON is written: without spaces, characters as they are.
    kind += " compact" if json.dumps(value, ensure_ascii=False, separators=(",", ":")) == answer.text else " in another style"
    if isinstance(value, dict):
        for key in value.get("timings", {}):  # these cannot be equal
            assert value["timings"][key] >= 0
            value["timings"][key] = "ms"
        if "id" in value and "filename" in value:
            assert len(value["id"]) == 12
            value["id"] = "id"
        if "error" in value:  # both names are random
            value["error"] = re.sub(r"marker_viewer_\w+/[0-9a-f]{12}\.", "folder/id.", str(value["error"]))
    return answer.status_code, kind, value


# one after another for Python, whose PDFium is not made for threads
with ThreadPoolExecutor(4) as pool:
    ours = pool.map(lambda case: ask(port, case), cases)
    theirs = [ask(reference, case) for case in cases]
# The port's JSON parser has its own words for what is wrong.
reworded = [("POST", "/marker", {"data": "{", "headers": {"Content-Type": "application/json"}})]
equal = 0
for case, a, b in zip(cases, theirs, ours):
    if case in reworded and a[0] == b[0]:
        a[2]["detail"][0]["ctx"] = b[2]["detail"][0]["ctx"]
    # As text: 0, 0.0 and -0.0 are not the same, nor is another order of keys.
    if json.dumps(a) == json.dumps(b):
        equal += 1
        continue
    print(str(case)[:300])
    if isinstance(a[2], dict) and isinstance(b[2], dict) and a[:2] == b[:2]:
        for key in sorted(a[2].keys() | b[2].keys()):
            if a[2].get(key) != b[2].get(key):
                if isinstance(a[2].get(key), list) and len(a[2][key]) == len(b[2].get(key) or []):
                    for x, y in zip(a[2][key], b[2][key]):
                        if x != y:
                            print(f"  {key}\n    python {str(x)[:700]}\n    rust   {str(y)[:700]}")
                    continue
                print(f"  {key}\n    python {str(a[2].get(key))[:700]}\n    rust   {str(b[2].get(key))[:700]}")
    else:
        print(f"  python {str(a)[:700]}\n  rust   {str(b)[:700]}")
print(f"{equal}/{len(cases)} answers equal")
sys.exit(not cases or equal != len(cases))
