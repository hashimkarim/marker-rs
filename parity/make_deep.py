"""Small books, pages and documents with elements deep in each other, on both
sides of the limit of 256 open elements that libxml2 has for books, and as deep
as Python can go with pages and documents.

  python parity/make_deep.py <folder for books and documents> <folder for pages>
"""
import sys
import zipfile
from pathlib import Path

out, pages = map(Path, sys.argv[1:])
for folder in (out, pages):
    folder.mkdir(parents=True, exist_ok=True)


def archive(name, files):
    with zipfile.ZipFile(out / name, "w", zipfile.ZIP_DEFLATED) as z:
        for path, data in files.items():
            z.writestr(path, data)


def book(name, page):
    archive(name, {
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
        '<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>',
        "book.opf": '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="i"><metadata '
        'xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="i">x</dc:identifier><dc:title>t</dc:title><dc:language>en</dc:language>'
        '</metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" '
        'media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>',
        "a.xhtml": page,
        "b.xhtml": "<html><body><p>The next chapter.</p></body></html>",
    })


INSIDE = ("text", "<i>inside</i> text", "text<br/>more<img src='x.png'/>end", "<p>one<p>two", "<!-- note -->text", "</q>text", "<br>", "a<hr>b")
for depth in (*range(248, 262), 300, 1000, 20000):
    for i, inside in enumerate(INSIDE):
        tag = ("b", "span", "unknown")[(depth + i) % 3]
        end = f"</{tag}>" * depth if i % 2 else ""
        book(f"{tag}-{depth}-{i}.epub", f"<html><head><title>t</title></head><body><p>Before.</p>{f'<{tag}>' * depth}{inside}{end}<p>After.</p></body></html>")
    # Without html and body, which are added; the head is no longer open.
    book(f"bare-{depth}.epub", "<title>t</title>" + "<i>" * depth + "text" + "</i>" * depth + "after")
    book(f"list-{depth}.epub", "<html><body>" + "<ul><li>" * (depth // 2) + "text")
for depth in (20, 60, 100):
    for tag in ("div", "b", "blockquote", "unknown"):
        (pages / f"{tag}-{depth}.html").write_text(f"<p>Before.</p>{f'<{tag}>' * depth}text{f'</{tag}>' * depth}<p>After.</p>")
    (pages / f"calc-{depth}.html").write_text(f"<p style='width:{'calc(' * depth}10px{')' * depth}'>text</p>")
    (pages / f"rules-{depth // 2}.html").write_text("<style>p{" + "&{" * (depth // 2) + "color:red" + "}" * (depth // 2) + "}</style><p>text</p>")
(pages / "hidden-3000.html").write_text("<div style='display:none'>" + "<div>" * 3000 + "</div>" * 3001 + "<p>text</p>")
for depth in (100, 300, 600, 900, 960):
    steps = "".join(f"--a{i}:var(--a{i + 1});" for i in range(depth))
    (pages / f"variables-{depth}.html").write_text(f"<style>p{{{steps}--a{depth}:300px;width:var(--a0)}}</style><p>{'text ' * 99}</p>")

W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
TEXT = "<w:p><w:r><w:t>text</w:t></w:r></w:p>"
for name, start, end, depths in (("table", "<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>", (10, 30, 50)),
                                 ("control", "<w:sdt><w:sdtContent>", "</w:sdtContent></w:sdt>", (50, 100))):
    for depth in depths:
        archive(f"{name}-{depth}.docx", {
            "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
            'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" '
            'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
            "_rels/.rels": '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="a" '
            'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
            "word/document.xml": f"<w:document {W}><w:body>{start * depth}{TEXT}{end * depth}</w:body></w:document>",
        })
