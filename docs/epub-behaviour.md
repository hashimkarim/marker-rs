# What the EPUB module has to do

This describes `crates/office/src/epub/mod.rs` for someone who writes it anew.
Do not read the present module, its history, or the source of any library for
EPUB files. Terms are those of the EPUB specifications (Open Container Format,
Open Packaging Format, EPUB 2.0.1 and 3). Everything here can be observed from
outside: what files go in, and what text comes out.

## Interface

```rust
/// crates/office/src/epub/mod.rs, public as `office::epub`
pub fn to_html(path: &std::path::Path) -> crate::Result<String>
```

`crate::Result<T>` is `Result<T, String>`. The caller renders the returned HTML
as one PDF with Marker's own style sheet; it needs nothing else from the book.

May be used, as nothing in them comes from a library for EPUB files:

- `epub/html.rs`: `parse(&[u8]) -> Option<Element>` reads HTML as libxml2 does
  and gives the root element, or `None` for a document without content.
  It stops where more than 256 elements are open, as libxml2 does.
  `write(&[Node], Option<usize>, &mut String)` writes nodes as libxml2 does with
  indentation, which starts at the given depth.
- `crate::archive`: `Archive::open`, `read(name)`, `contains(name)`, and
  `split`, `join`, `normalize` for paths with `/`. It has the limits for hostile
  archives; do not read ZIP files another way.
- `xml::parse_lenient`, `soup::Soup`, `pyext` (`unquote` decodes percent signs,
  `decode_utf8`), `base64`.

## From the file to its resources

1. `META-INF/container.xml` names the package document: the `full-path` of the
   `rootfile` with the media type `application/oebps-package+xml`, at any depth.
   If there are several, the last one in the document counts, but each needs a
   `full-path`. Its path is normalised (`a/../b` is `b`).
2. The resources of the publication are the `item` elements of the package's
   `manifest`, **in the order of the manifest**. The order in the `spine` and
   `linear` have no effect. The `metadata`, `manifest` and `spine` are children
   of the root element, whatever its name; of several with one name the first
   counts. All elements need the namespace of their specification.
3. The path of a resource is its `href`, with percent signs decoded, relative to
   the folder of the package document, normalised. For the navigation document
   (an XHTML item with the property `nav`) percent signs are *not* decoded.
4. Every resource of the manifest has to be in the archive, undamaged.

What a resource is, from its `media-type` and its `properties` (separated by
spaces only, not by line ends):

| Media type | Property | It is |
| --- | --- | --- |
| `application/xhtml+xml` | `nav` | a content document, at its place in the manifest |
| `application/xhtml+xml` | `cover` (and not `nav`) | a page with an empty cover, see below |
| `application/xhtml+xml` | anything else, or none | a content document |
| `image/jpeg`, `image/jpg`, `image/png`, `image/svg+xml` | `cover-image` | nothing: references to it stay as they are |
| the same | anything else, or none | an image |
| any other, or none, except NCX (`application/x-dtbncx+xml`) and SMIL (`application/smil+xml`) | any | an image if the file name ends in `.jpg`, `.jpeg`, `.gif`, `.tiff`, `.tif` or `.png` in any case and has something other than dots before that; else nothing |

Media types are compared exactly, with their case. `image/jpg` is treated as
`image/jpeg` from here on. If an image of the last row has an empty media type
(`media-type=""`), it gets the one of its ending: `image/jpeg`, `image/gif`,
`image/tiff` or `image/png`.

## The HTML

For each content document and cover page, in order, one HTML document; the
documents follow one another without anything in between.

Each starts with these lines (`⏎` is a line feed, here only to show the end):

```text
<?xml version='1.0' encoding='utf-8'?>⏎
<!DOCTYPE html>⏎
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" epub:prefix="z3998: http://www.daisy.org/z3998/2012/vocab/structure/#" lang="en" xml:lang="en">⏎
```

**A cover page** goes on with exactly this, whatever the resource contains:

```text
  <head>⏎
    <title>Cover</title>⏎
  </head>⏎
  <body><img src="" alt="Cover"/>⏎
 </body>⏎
</html>⏎
```

**A content document** goes on with an empty `head` and a `body`, as
`html::write` writes them at depth 1, then `</html>` and a line feed. The `body`
has the children of the source's `body`, read by `html::parse`:

- without the attributes of the source's `body`, `head` and `html`;
- without the text before its first child that is not text. If all of it is
  text, nothing is left;
- a document without a `body` as a child of the root gives an empty one.

**Images** are then put into the text. The whole text is parsed with
`soup::Soup` and written with `soup.html(0)`, which is the result. Before that,
for each `src` of an `img` element and each `xlink:href` of an `image` element:

- remove every `../` in the value, wherever it stands;
- if the rest is exactly the `href` of an image of the manifest with its percent
  signs decoded, but otherwise as written there (not normalised, not relative to
  the document), the value becomes `data:<media type>;base64,<content>`. The
  media type is the one of the manifest, or the word `None` if it has none. If
  two images have the same `href`, the last one counts;
- else it stays as it is. The value itself is not decoded, so `a%20b.png` does
  not find `a b.png`.

## Books that are refused

The result is an error, in your own words, if:

- the file is no ZIP archive, or something that is needed is missing or broken
  in it (`Archive` reports that), or an XML document cannot be parsed;
- there is no package document where the container says;
- the package has no `metadata`, `manifest` or `spine`. `metadata` also has to
  declare the Dublin Core namespace (`http://purl.org/dc/elements/1.1/`) or have
  a child in it;
- an `item` has no `href`, or its file is not in the archive;
- a content document has nothing in it (`html::parse` gives `None`). Content of
  a cover page does not matter;
- a resource whose name ends in `.css`, in any case and with something other than
  dots before that, is not UTF-8. This does not hold for documents, cover pages,
  SMIL and the four media types of images in the table, but it does for NCX.
  Style sheets have no other effect;
- the `spine` has a `toc` that is not empty and
  - no item has that `id`. The first one with it counts. An item for a cover
    page has the `id` `cover` in place of its own, and its file is then
    `cover.xhtml` in the folder of the package document, whatever its `href`,
  - the item's file is not in the archive or not XML,
  - it has no `navMap` as a child of the root, or a `navLabel` that is a child of
    the `navMap` or of a `navPoint` in it (at any depth, one directly in the
    other) has nothing in it or only text. A comment in it is enough;
- there is a navigation document (only the first one counts), and
  - it is empty,
  - the `spine` has no `toc`, or an empty one, and there is no `nav` element of
    the type `toc`; or that `nav` has no `ol` as a child,
  - it has a `nav` of the type `page-list` without an `ol` as a child,
  - in one of these lists, at any depth, the first `a` of an `li` has no `href`.

  The type is any attribute of the `nav` with exactly that value, and the first
  `nav` with it counts. The list is the first `ol` in the `nav`, its entries are
  the `li` in it, and the next depth is the first `ol` in an `li`: always as
  children, not deeper. If the `spine` has a
  `toc`, the `nav` of the type `toc` is not looked at.

Nothing else is refused: unknown elements and properties, wrong versions, a
missing `mimetype` file and metadata without a title are all fine.

Two things differ from Python on purpose (docs/PORT.md, "Deliberate
differences"): a processing instruction directly in the `metadata` is fine, and
books that would read or write more than 1 GB are refused.

## How to test

`source env.sh` first. The results of Python are on the disk already, so Python
does not have to run, and its libraries do not have to be opened. If they are
missing, the scripts make them.

```sh
export ANY_ERROR=1   # where both fail, the words may differ
parity/files.sh "$MARKER_RS_DATA/bench/office/epub" html  # 46 books of public test suites
PARITY_ALONE=1 parity/files.sh "$MARKER_RS_DATA/bench/books-output" no_ocr  # 44 of them
parity/files.sh "$MARKER_RS_DATA/bench/books" html      # 2000 books with broken HTML
parity/files.sh "$MARKER_RS_DATA/bench/packages" html   # 2000 books with all of the above, 507 of them refused
parity/files.sh "$MARKER_RS_DATA/bench/broken-zips" html
```

`no_ocr` cannot be compared on `mahabharata`, for which Python needs too much
memory, nor on `jlreq-in-english`, on which it crashes. `PARITY_ALONE=1` converts
each book in a process of its own.

All of them have to be equal. `parity/make_books.py` and
`parity/make_packages.py` write the made-up books.
