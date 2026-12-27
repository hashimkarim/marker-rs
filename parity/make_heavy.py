"""Small files that grow to gigabytes when they are read. Unlike those of
parity/make_hostile.py they name no size, so nothing can be refused before.

  python parity/make_heavy.py <folder>
"""
import sys
import zipfile
import zlib
from pathlib import Path

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)

PACKAGE = "http://schemas.openxmlformats.org/package/2006"
OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
with zipfile.ZipFile(out / "paragraphs.docx", "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("[Content_Types].xml", f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" '
               f'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" '
               'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
    z.writestr("_rels/.rels", f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="a" Type="{OFFICE}/officeDocument" Target="word/document.xml"/></Relationships>')
    paragraph = b"<w:p><w:r><w:t>x</w:t></w:r></w:p>"
    with z.open("word/document.xml", "w") as f:
        f.write(b'<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>')
        for _ in range(400):
            f.write(paragraph * ((1 << 20) // len(paragraph)))
        f.write(b"</w:body></w:document>")

(out / "cells.html").write_text("<table>" + ("<tr>" + "<td>x</td>" * 10 + "</tr>") * 100000 + "</table>")

# Letters, each of its own.
line = b"BT /F1 9 Tf %d %d Td (x) Tj ET\n"
content = zlib.compress(b"".join(line % (i * 7919 % 600, i * 104729 % 780) for i in range(2500000)), 6)
objects = [
    b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
    b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
    b"<</Filter/FlateDecode/Length %d>>stream\n" % len(content) + content + b"\nendstream",
    b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
]
data, places = b"%PDF-1.4\n", []
for i, o in enumerate(objects, 1):
    places.append(len(data))
    data += b"%d 0 obj\n" % i + o + b"\nendobj\n"
table = b"".join(b"%010d 00000 n \n" % p for p in places)
data += b"xref\n0 6\n0000000000 65535 f \n" + table + b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % len(data)
(out / "letters.pdf").write_bytes(data)
