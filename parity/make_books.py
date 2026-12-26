"""Write books with broken HTML in them, to compare its repair.

  python parity/make_books.py <output-dir> [count]
"""
import random
import sys
import zipfile
from pathlib import Path

NAMES = (
    "a abbr address b big blockquote body br caption center col colgroup dd div dl dt em fieldset font form frame "
    "frameset h1 h2 h6 head hr html i iframe image img input legend li link listing menu meta noframes noscript ol "
    "option optgroup p plaintext pre s script section select small span strike style sub svg table tbody td textarea "
    "tfoot th thead title tr tt u ul xmp P DIV Td o:p epub:switch"
).split()
TEXTS = [
    "text", " ", "\n", "\t two  words ", "&amp;", "&lt;b&gt;", "&nbsp;", "&copy", "&copyright;", "&notin;", "&notit;",
    "&#65;", "&#x41", "&#150;", "&#0;", "&#xD800;", "&#x110000;", "&;", "&#;", "&#x;", "& ", "&unknown;", "<", "< ",
    "</", "</ >", "</>", "<3", "<!", "<!x>", "<!-- c -->", "<!-->", "<!--->", "<!-- a -- b --!>", "<!--", "-->", "<?pi a?>",
    "<?", "<!DOCTYPE html>", "<!doctype x PUBLIC \"a\" 'b'>", "<![CDATA[ x ]]>", "]]>", "é", "日本", "\r\n", "\r", "\0",
    "\x01", "\x0c", "\"", "'", ">", "/>", "=", "\u00a0", "\ufeff",
]
VALUES = [
    "", "=", "=x", "='a b'", '="a&amp;b"', '="a&copy=1&copy;&lt"', "=\"new\nline\tx\"", "= y", " = 'z'", "=a/b", "=a&gt;b",
    '="<p>"', "='\"'",
]
ATTRS = "class id href src checked compact CHECKED xlink:href data-x style / x\"y < é".split()


def tag(rng):
    name = rng.choice(NAMES)
    if rng.random() < 0.4:
        return f"</{name}{rng.choice(['', '', '', ' ', ' x=y', '/', ' /'])}{rng.choice(['>', '>', '>', '>', '>', '>', ''])}"
    attrs = "".join(
        rng.choice([" ", " ", " ", "\n", "/"]) + rng.choice(ATTRS) + rng.choice(VALUES)
        for _ in range(rng.choice([0, 0, 0, 1, 1, 2, 4]))
    )
    return f"<{name}{attrs}{rng.choice(['', '', '', '', ' ', '/', ' /'])}{rng.choice(['>'] * 15 + [''])}"


def page(rng):
    parts = [tag(rng) if rng.random() < 0.6 else rng.choice(TEXTS) for _ in range(rng.choice([3, 8, 20, 60]))]
    start = rng.choice(["", "", "<html><body>", "<!DOCTYPE html><html><head><title>t</title></head><body>", "<p>", "<div>"])
    return start + "".join(parts)


def main():
    folder, count = Path(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 2000
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(count):
        with zipfile.ZipFile(folder / f"{i:05}.epub", "w", zipfile.ZIP_DEFLATED) as book:
            book.writestr("META-INF/container.xml", (
                '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile '
                'full-path="b/p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>'
            ))
            book.writestr("b/p.opf", (
                '<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"/>'
                '<manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine/></package>'
            ))
            book.writestr("b/a.xhtml", page(random.Random(i)).encode())


if __name__ == "__main__":
    main()
