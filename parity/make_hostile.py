"""Files whose numbers ask for far more memory than any file needs, one for
each place where the port makes something of a size that the file names.

  python parity/make_hostile.py <folder>
"""
import struct
import sys
import zipfile
import zlib
from pathlib import Path

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)


def pdf(name, box, content=b"BT /F1 24 Tf 100 100 Td (Hello) Tj ET", extra=b"", count=1):
    objects = [
        b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count %d>>" % count,
        b"<</Type/Page/Parent 2 0 R/MediaBox[" + box + b"]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>/XObject<</I 6 0 R>>>>>>",
        b"<</Length %d>>stream\n" % len(content) + content + b"\nendstream",
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
        extra or b"<<>>",
    ]
    data, places = b"%PDF-1.4\n", []
    for i, o in enumerate(objects, 1):
        places.append(len(data))
        data += b"%d 0 obj\n" % i + o + b"\nendobj\n"
    table = b"".join(b"%010d 00000 n \n" % p for p in places)
    end = b"trailer<</Size 7/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % len(data)
    (out / name).write_bytes(data + b"xref\n0 7\n0000000000 65535 f \n" + table + end)


pdf("page-huge.pdf", b"0 0 1000000 1000000")
pdf("page-large.pdf", b"0 0 100000 100000")
pdf("page-wide.pdf", b"0 0 100000000 10")
pdf("page-count.pdf", b"0 0 612 792", count=2000000000)
picture = b"<</Type/XObject/Subtype/Image/Width 2000000/Height 2000000/ColorSpace/DeviceRGB/BitsPerComponent 8/Length 3>>stream\nabc\nendstream"
pdf("image-huge.pdf", b"0 0 612 792", b"q 500 0 0 500 50 50 cm /I Do Q", picture)

BIG = 60000


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">2I5B", BIG, BIG, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"\0" * 1000)) + chunk(b"IEND", b"")
(out / "png.png").write_bytes(png)
gif = b"GIF89a" + struct.pack("<2H3B", BIG, BIG, 0x80, 0, 0) + b"\0" * 6 + b"," + struct.pack("<4HB", 0, 0, BIG, BIG, 0) + b"\x02\x02\x44\x01\0;"
(out / "gif.gif").write_bytes(gif)
bmp = struct.pack("<2sI2HI", b"BM", 100, 0, 0, 62) + struct.pack("<3I2H6I", 40, 2**31 - 1, 2**23, 1, 8, 1, 0, 0, 0, 2, 0) + b"\0" * 50
(out / "bmp.bmp").write_bytes(bmp)


def tiff(name, w, h, compression=1, more=()):
    data = b"\0" * 64
    tags = [(256, 4, 1, w), (257, 4, 1, h), (258, 3, 1, 8), (259, 3, 1, compression), (262, 3, 1, 1), (277, 3, 1, 1), *more]
    if not more:
        tags += [(273, 4, 1, 8), (278, 4, 1, h), (279, 4, 1, len(data))]
    tags.sort()
    body = struct.pack("<H", len(tags)) + b"".join(struct.pack("<2H2I", *t) for t in tags) + bytes(4)
    (out / name).write_bytes(b"II*\0" + struct.pack("<I", 8 + len(data)) + data + body)


tiff("tiff.tif", 4000000, 4000000, 5)
tiff("tiff-tile.tif", 10, 10, 5, [(322, 4, 1, 2**30), (323, 4, 1, 2**30), (324, 4, 1, 8), (325, 4, 1, 64)])
tiff("tiff-lines.tif", 2**31, 1, 3)
(out / "psd.psd").write_bytes(b"8BPS" + struct.pack(">H6x3H2x", 1, 3, 0, 0)[:0] + struct.pack(">H6xH2I2H", 1, 3, 300000, 300000, 8, 3) + bytes(12) + struct.pack(">H", 1) + bytes(99))
from PIL import Image  # noqa: E402

for name in ("webp.webp", "jpeg.jpg", "jpeg2000.jp2", "avif.avif"):
    Image.new("RGB", (64, 64), "red").save(out / name)


def patch(name, old, new, count=1):
    data = (out / name).read_bytes()
    assert old in data, name
    (out / name).write_bytes(data.replace(old, new, count))


at = (out / "jpeg.jpg").read_bytes().index(b"\xff\xc0")
data = bytearray((out / "jpeg.jpg").read_bytes())
data[at + 5 : at + 9] = struct.pack(">2H", 65000, 65000)
(out / "jpeg.jpg").write_bytes(data)
patch("jpeg2000.jp2", struct.pack(">2I", 64, 64), struct.pack(">2I", 2**31, 2**31), 9)
patch("avif.avif", b"ispe" + struct.pack(">3I", 0, 64, 64), b"ispe" + struct.pack(">3I", 0, 2**31, 2**31), 9)
vp8x = b"VP8X" + struct.pack("<I", 10) + b"\0" * 4 + b"\xff\xff\x03\xff\xff\x03"
body = b"WEBP" + vp8x + (out / "webp.webp").read_bytes()[12:]
(out / "webp.webp").write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)

PAGES = {
    "colspan": "<table><tr>" + "<td colspan=100000>x</td>" * 300 + "</tr>" + "<tr><td>y</td></tr>" * 300 + "</table>",
    "rowspan": "<table><tr>" + "<td colspan=100000 rowspan=100000>x</td>" * 20 + "</tr>" + "<tr><td>y</td></tr>" * 3000 + "</table>",
    "colspan-digits": f"<table><tr><td colspan={'9' * 30}>x</td></tr></table>",
    "page-size": "<style>@page{size:100000000px 100000000px}</style><p>x",
    "tab-size": "<pre style='tab-size:2000000000'>a\tb</pre>",
    "grid-row": "<div style='display:grid'><p style='grid-row:2000000000'>x</p></div>",
    "grid-row-back": "<div style='display:grid'><p style='grid-row:-2000000000'>x</p></div>",
    "grid-span": "<div style='display:grid'><p style='grid-column:span 2000000000'>x</p></div>",
    "grid-repeat": "<div style='display:grid;grid-template-columns:repeat(2000000000,1px)'><p>x</p></div>",
    "counter": "<style>@counter-style s{system:symbolic;symbols:'abcdefgh'}li{list-style:s}</style><ol start=2000000000><li>x</ol>",
    "counter-pad": "<style>@counter-style s{system:numeric;symbols:'0' '1';pad:2000000000 'abcdefgh'}li{list-style:s}</style><ol><li>x</ol>",
    "gradient": "<div style='width:900px;height:900px;background:repeating-radial-gradient(red 0,blue 0.0000001px)'>x</div>",
    "gradient-line": "<div style='width:900px;height:900px;background:repeating-linear-gradient(red 0,blue 0.0000001px)'>x</div>",
    "columns": "<div style='columns:2000000000'>x</div>",
    "font-size": "<p style='font-size:1000000000px'>x</p>",
    "svg-size": "<svg width=1000000000 height=1000000000><rect width=9 height=9 /></svg>",
    "svg-pattern": "<svg width=900 height=900><pattern id=p width=.0001 height=.0001 patternUnits=userSpaceOnUse><rect width=1 height=1 /></pattern>"
    "<rect width=900 height=900 fill='url(#p)' /></svg>",
    "svg-dash": "<svg width=900 height=900><path d='M0 0L900 900' stroke=red stroke-dasharray=.0000001 /></svg>",
    "border-image": "<div style='width:900px;height:900px;border:9px solid;border-image:linear-gradient(red,blue) .000001 repeat'>x</div>",
}
for name, page in PAGES.items():
    (out / f"{name}.html").write_text(page)

# Tags in tags, far deeper than Python's 1000 calls or libxml2's 256 levels.
DEEP = 300000
for name, tag, end in (("div", "<div>", "</div>"), ("b", "<b>", ""), ("unknown", "<x>", "</x>"), ("table", "<table><tr><td>", ""),
                       ("list", "<ul><li>", "</li></ul>"), ("svg", "<svg><g>", ""), ("math", "<math><mrow>", "")):
    page = f"<html><body>{tag * DEEP}text{end * DEEP}</body></html>"
    (out / f"deep-{name}.html").write_text(page)
    with zipfile.ZipFile(out / f"deep-{name}.epub", "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("mimetype", "application/epub+zip")
        z.writestr("META-INF/container.xml", '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
                   '<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
        z.writestr("book.opf", '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="i"><metadata '
                   'xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="i">x</dc:identifier><dc:title>t</dc:title></metadata>'
                   '<manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/></spine></package>')
        z.writestr("a.xhtml", page)
(out / "deep-allowed.html").write_text("<div>" * 900 + "text")
(out / "deep-hidden.html").write_text("<div style='display:none'>" + "<div>" * DEEP + "text")
(out / "deep-formats.html").write_text("<p>" + "".join(f"<b a={i}>" for i in range(9000)) + "<p>x" * 9000)
(out / "deep-ends.html").write_text("<div>" * 9000 + "</x>" * DEEP + "text")
(out / "deep-calc.html").write_text(f"<p style='width:{'calc(' * DEEP}1px{')' * DEEP}'>x</p>")
(out / "deep-rules.html").write_text("<style>p{" + "{" * DEEP + "}</style><p>x</p>")
(out / "deep-not.html").write_text("<style>" + ":not(" * DEEP + "a" + ")" * DEEP + "{color:red}</style><p>x</p>")

W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
TEXT = "<w:p><w:r><w:t>text</w:t></w:r></w:p>"
for name, start, end in (("table", "<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>"), ("control", "<w:sdt><w:sdtContent>", "</w:sdtContent></w:sdt>")):
    for depth in (400, DEEP):
        with zipfile.ZipFile(out / f"deep-{name}-{depth}.docx", "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr("[Content_Types].xml", '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
                       'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" '
                       'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
            z.writestr("_rels/.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="a" '
                       'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
            z.writestr("word/document.xml", f"<w:document {W}><w:body>{start * depth}{TEXT}{end * depth}</w:body></w:document>")

SHEET = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
import openpyxl  # noqa: E402

book = openpyxl.Workbook()
book.active["A1"] = "a"
book.save(out / "plain.xlsx")


def workbook(name, change):
    with zipfile.ZipFile(out / "plain.xlsx") as old, zipfile.ZipFile(out / name, "w", zipfile.ZIP_DEFLATED) as new:
        for item in old.infolist():
            data = old.read(item)
            new.writestr(item.filename, change(data.decode()) if "sheet1" in item.filename else data)


workbook("merged.xlsx", lambda s: s.replace("</sheetData>", '</sheetData><mergeCells count="1"><mergeCell ref="A1:XFD1048576"/></mergeCells>'))
workbook("far-cell.xlsx", lambda s: s.replace("</sheetData>", '<row r="1048576"><c r="XFD1048576"><v>1</v></c></row></sheetData>'))
workbook("deep.xlsx", lambda s: s.replace("</sheetData>", "</sheetData>" + "<a>" * DEEP + "</a>" * DEEP))
workbook("link.xlsx", lambda s: s.replace("</sheetData>", '</sheetData><hyperlinks><hyperlink ref="A1:XFD1048576" location="x"/></hyperlinks>'))
(out / "plain.xlsx").unlink()


def bomb(name, declared, compressed_of):
    """An archive whose large entry says that it is small."""
    path = out / name
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>')
        z.writestr("_rels/.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="a" '
                   'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        with z.open("word/document.xml", "w", force_zip64=False) as f:
            for _ in range(compressed_of >> 20):
                f.write(b" " * (1 << 20))
    data = bytearray(path.read_bytes())
    for mark, offset in ((b"PK\x03\x04", 22), (b"PK\x01\x02", 24)):
        at = data.rindex(mark)
        struct.pack_into("<I", data, at + offset, declared)
    path.write_bytes(data)


bomb("bomb.docx", 1000, 3 << 29)
