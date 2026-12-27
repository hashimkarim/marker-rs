"""Write books whose packages differ: where files are, how they are named, what
the manifest, the spine and the tables of contents say, and what is wrong.

  python parity/make_packages.py <output-dir> [count]
"""
import base64
import os
import random
import sys
import zipfile
from pathlib import Path
from urllib.parse import quote

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
SVG = b'<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><rect width="9" height="9"/></svg>'
CONTAINER = "urn:oasis:names:tc:opendocument:xmlns:container"
OPF = "http://www.idpf.org/2007/opf"
OPF_TYPE = "application/oebps-package+xml"
XHTML = "application/xhtml+xml"
NAMES = ["p", "ü", "a b", "x%20y", "Part.One", "p&q", "deep/er/p", "../up", "./dot", ".hidden", "P"]
IMAGES = [
    ("i.png", "image/png", PNG), ("i.jpg", "image/jpg", PNG), ("I.JPEG", "image/jpeg", PNG), ("d.svg", "image/svg+xml", SVG),
    ("i.gif", "image/gif", PNG), ("i.webp", "image/webp", PNG), ("noname", "image/png", PNG), ("t.tif", "image/tiff", PNG),
    ("w.png", "application/octet-stream", PNG), ("a b.png", "image/png", PNG), ("img/n.png", "image/png", PNG), ("n.png", None, PNG),
]


def xml(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace('"', "&quot;")


def chance(rng, share):
    return rng.random() < share


def chapter(rng, n, images):
    body = [f"<h1>Chapter {n}</h1>", "<p>Some <b>text</b> &amp; more.</p>"]
    for name, _, _ in rng.sample(images, min(len(images), rng.choice([0, 1, 2]))):
        source = rng.choice([name, name, quote(name), f"../{name}", f"../../{name}", f"./{name}", f"/{name}", f"x/../{name}"])
        body.append(rng.choice([
            f'<img src="{xml(source)}" alt="a"/>', f'<p><img alt="b" src="{xml(source)}" class="c"></p>',
            f'<svg xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="{xml(source)}" width="5"/></svg>',
        ]))
    rng.shuffle(body)
    body = "".join(body)
    head = rng.choice(["", "<head><title>T</title></head>", "<head><title/><style>p { color: red }</style></head>"])
    return rng.choice([
        f'<?xml version="1.0" encoding="utf-8"?>\n<html xmlns="http://www.w3.org/1999/xhtml">{head}<body>{body}</body></html>',
        f'<!DOCTYPE html>\n<html lang="de" xml:lang="de">{head}<body class="x" id="y">\n  {body}\n</body></html>',
        f"text first {body}", f"<html>{head}</html>" if chance(rng, 0.1) else body, "" if chance(rng, 0.2) else f"<div>{body}</div>",
    ]).encode()


def navigation(rng, chapters):
    link = lambda c: rng.choice(['<a href="{}">{}</a>', "<span>{1}</span>", '<a href="{}"><i>{}</i></a>']).format(xml(quote(c)), xml(c))
    items = "".join(f"<li>{link(c)}</li>" for c in chapters)
    if chance(rng, 0.3):
        items += f"<li><span>More</span><ol>{items}</ol></li>"
    if chance(rng, 0.05):
        items += "<li><a>nowhere</a></li>"
    kind = "toc" if chance(rng, 0.93) else "other"
    pages = '<nav epub:type="page-list"><ol><li><a href="p#1">1</a></li></ol></nav>' if chance(rng, 0.2) else ""
    items = f"<ol>{items}</ol>" if chance(rng, 0.95) else items
    return (f'<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>N</title></head>'
            f'<body><nav epub:type="{kind}"><h2>Contents</h2>{items}</nav>{pages}</body></html>').encode()


def ncx(rng, chapters):
    point = lambda n, c, inner="": (
        f'<navPoint id="n{n}" playOrder="{n}"><navLabel>{"" if chance(rng, 0.02) else f"<text>{xml(c)}</text>"}</navLabel>'
        f'<content src="{xml(quote(c))}"/>{inner}</navPoint>')
    points = "".join(point(n, c, point(99, c) if chance(rng, 0.2) else "") for n, c in enumerate(chapters))
    points = f"<navMap>{points}</navMap>" if chance(rng, 0.96) else ""
    return f'<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><head/><docTitle><text>B</text></docTitle>{points}</ncx>'.encode()


def write(rng, path):
    folder = rng.choice(["", "", "OEBPS/", "OEBPS/", "a/b/", "Ö b/"])
    images = rng.sample(IMAGES, rng.choice([0, 1, 2, 4]))
    chapters = [f"{name}{rng.choice(['.xhtml', '.html', '.htm', ''])}" for name in rng.sample(NAMES, rng.choice([0, 1, 1, 2, 3]))]
    files, items = {}, []

    def add(id, name, kind, content, properties=None):
        href = quote(name) if "%" in name or chance(rng, 0.6) else name
        fields = [("id", id), ("href", href), ("media-type", kind), ("properties", properties)]
        fields = [(k, v) for k, v in fields if v is not None and not chance(rng, 0.002)]
        rng.shuffle(fields)
        items.append("<item " + " ".join(f'{k}="{xml(v)}"' for k, v in fields) + "/>")
        if not chance(rng, 0.004):
            files[str(Path(os.path.normpath(folder + name)))] = content

    for n, name in enumerate(chapters):
        kind = XHTML if chance(rng, 0.9) else rng.choice(["text/html", "application/xml", "application/x-dtbook+xml", "TEXT/HTML", None])
        properties = rng.choice([None] * 8 + ["svg", "scripted remote-resources", "cover", "cover svg"])
        add(f"c{n}", name, kind, chapter(rng, n, images), properties)
    for n, (name, kind, content) in enumerate(images):
        add(f"i{n}", name, kind, content, "cover-image" if chance(rng, 0.15) else None)
    if chance(rng, 0.5):
        add("css", "s.css", "text/css", "p { content: 'é' }".encode("latin-1" if chance(rng, 0.05) else "utf-8"))
    if chance(rng, 0.5):
        add("nav", "n av.xhtml" if chance(rng, 0.05) else "nav.xhtml", XHTML, navigation(rng, chapters), rng.choice(["nav", "nav", "nav svg", "scripted nav"]))
    has_ncx = chance(rng, 0.5)
    if has_ncx:
        add("ncx", "toc.ncx", "application/x-dtbncx+xml", ncx(rng, chapters))
    if chance(rng, 0.1):
        add("font", "f.otf", rng.choice(["font/otf", "application/vnd.ms-opentype"]), b"OTTO")
    if chance(rng, 0.2):
        rng.shuffle(items)
    refs = [f'<itemref idref="c{n}"{rng.choice(["", "", chr(32) + "linear=" + chr(34) + "no" + chr(34)])}/>' for n in range(len(chapters))]
    if chance(rng, 0.2):
        rng.shuffle(refs)
    toc = ' toc="ncx"' if has_ncx and chance(rng, 0.9) else ' toc="missing"' if chance(rng, 0.03) else ""
    dc = ' xmlns:dc="http://purl.org/dc/elements/1.1/"' if chance(rng, 0.97) else ""
    title = "<dc:title>Book</dc:title><dc:language>en</dc:language>" if dc else ""
    parts = [
        f'<metadata{dc}>{title}<meta name="cover" content="i0"/></metadata>', f"<manifest>{''.join(items)}</manifest>",
        f"<spine{toc}>{''.join(refs)}</spine>",
        "<guide><reference type='cover' href='p.xhtml'/></guide>" if chance(rng, 0.2) else "",
    ]
    parts = [p for p in parts if not chance(rng, 0.008)]
    prefix = rng.choice(["", "", "", "opf:"])
    package = f'<package xmlns="{OPF}" version="{rng.choice(["2.0", "3.0"])}" unique-identifier="u">{"".join(parts)}</package>'
    if prefix:
        for name in ("package", "metadata", "manifest", "item", "spine", "itemref", "guide", "reference", "meta"):
            for a, b in ((f"<{name} ", f"<opf:{name} "), (f"<{name}>", f"<opf:{name}>"), (f"</{name}>", f"</opf:{name}>")):
                package = package.replace(a, b)
        package = package.replace("xmlns=", "xmlns:opf=", 1)
    name = folder + rng.choice(["content.opf", "p.opf"])
    roots = [f'<rootfile full-path="{xml(name)}" media-type="{OPF_TYPE}"/>']
    if chance(rng, 0.1):
        roots.insert(rng.choice([0, 1]), '<rootfile full-path="book.pdf" media-type="application/pdf"/>')
    if chance(rng, 0.02):
        roots = [f'<rootfile full-path="missing.opf" media-type="{OPF_TYPE}"/>']
    container = f'<?xml version="1.0"?><container version="1.0" xmlns="{CONTAINER}"><rootfiles>{"".join(roots)}</rootfiles></container>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as book:
        book.writestr("mimetype", "application/epub+zip", zipfile.ZIP_STORED)
        if not chance(rng, 0.01):
            book.writestr("META-INF/container.xml", container)
        book.writestr(name, package)
        for file, content in files.items():
            book.writestr(file, content)


def main():
    folder, count = Path(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 1000
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(count):
        write(random.Random(i), folder / f"{i:05}.epub")


if __name__ == "__main__":
    main()
