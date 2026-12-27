"""Office files whose archives say something wrong about one entry.

  python parity/make_broken_zips.py <folder with docx, pptx, xlsx, epub> <folder>
"""
import struct
import sys
import zipfile
from pathlib import Path

source, out = map(Path, sys.argv[1:])
out.mkdir(parents=True, exist_ok=True)
MAIN = {"docx": "word/document.xml", "pptx": "ppt/slides/slide1.xml", "xlsx": "xl/worksheets/sheet1.xml", "epub": None}
# The place of a number in the central directory, and what becomes of it.
FAULTS = {
    "small-size": (24, lambda n: n // 2),
    "zero-size": (24, lambda n: 0),
    "large-size": (24, lambda n: n + 1000),
    "huge-size": (24, lambda n: 400 << 20),
    "too-large": (24, lambda n: 600 << 20),
    "crc": (16, lambda n: n ^ 1),
    "short-data": (20, lambda n: n // 2),
}
for kind, main in MAIN.items():
    files = [f for f in sorted((source / kind).rglob(f"*.{kind}")) if zipfile.is_zipfile(f) and f.stat().st_size > 3000]
    for path in files:
        with zipfile.ZipFile(path) as z:
            names = z.namelist()
        name = main or next((n for n in names if n.endswith((".xhtml", ".html"))), None)
        if name in names:
            break
    data = path.read_bytes()
    entry = data.index(b"PK\x01\x02")
    while data[entry + 46 : entry + 46 + len(name)] != name.encode():
        entry = data.index(b"PK\x01\x02", entry + 4)
    for fault, (offset, change) in FAULTS.items():
        new = bytearray(data)
        number, = struct.unpack_from("<I", new, entry + offset)
        struct.pack_into("<I", new, entry + offset, change(number))
        (out / f"{fault}.{kind}").write_bytes(new)
