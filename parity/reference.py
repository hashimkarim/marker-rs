"""Dump the Python reference's intermediate results, one JSON file per PDF.

  python parity/reference.py <stage> <input-dir> <output-dir>

Run it in the environment described by parity/requirements.lock.
"""
import functools
import hashlib
import io
import json
import os
import re
import struct
import sys
import zlib
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor, wait
from concurrent.futures.process import BrokenProcessPool
from dataclasses import asdict
from multiprocessing import get_context
from pathlib import Path

STAGES = {}


def stage(fn):
    STAGES[fn.__name__] = fn
    return fn


@stage
def pdftext(path):
    from pdftext.extraction import dictionary_output, plain_text_output
    from pdftext.tables import table_cell_text

    pages = dictionary_output(str(path), keep_chars=True, flatten_pdf=True, quote_loosebox=False)
    tables = []
    for page in pages:
        w, h = page["width"], page["height"]
        areas = [[0, 0, w * 2, h * 2], [0, h * 0.5, w, h * 1.5]]
        tables.append(table_cell_text(areas, page, [w * 2, h * 2]))
    for page in pages:
        page["refs"] = [asdict(r) for r in page["refs"]]
    return {"pages": pages, "tables": tables, "plain": plain_text_output(str(path), sort=True)}


@functools.cache
def engine():
    from marker.ocr.indra import IndraRecognitionPredictor

    return IndraRecognitionPredictor(threads=4).engine


OCR_PAGES = 12  # of each document, also read without the text layer


@stage
def indra(path):
    """Detection and recognition alone, then whole pages with and without the
    text layer."""
    import numpy as np
    import pypdfium2 as pdfium
    from indra_ocr import Converter
    from indra_ocr.document import _render

    ocr = engine()
    ocr.table_heads = False
    doc = pdfium.PdfDocument(str(path))
    auto, always = (Converter(ocr, dpi=192.0, mode=m, image_ocr=True) for m in ("auto", "ocr"))

    def page_of(conv, i):
        p = conv._safe(lambda: conv.pdf_page(str(path), doc, i))
        return {
            "source": p.source, "note": p.note, "rotation": p.rotation, "skew": p.skew, "vertical": p.vertical,
            "lines": [{"box": list(ln.box), "text": ln.text, "conf": ln.conf} for ln in p.lines],
            "blocks": p.blocks, "markdown": p.markdown,
        }

    pages = []
    for i in range(len(doc)):
        out = {"auto": page_of(auto, i)}
        if i < OCR_PAGES:
            gray = _render(doc[i], auto.page_scale(doc[i]))
            boxes = ocr.detect(gray)
            read = ocr.recognize(gray, boxes)
            out["detect"] = np.asarray(boxes, np.float32).tolist()
            out["recognize"] = [[text, float(conf)] for text, conf, _ in read]
            out["ocr"] = page_of(always, i)
        pages.append(out)
    return pages


def image_sum(image):
    import zlib

    return [*image.size, zlib.crc32(image.convert("RGB").tobytes())]


def spans_of(line):
    return [
        {
            "polygon": s.polygon.polygon, "text": s.text, "font": s.font, "weight": s.font_weight,
            "size": s.font_size, "from": s.minimum_position, "to": s.maximum_position,
            "formats": sorted(s.formats), "url": s.url, "sup": s.has_superscript, "sub": s.has_subscript,
        }
        for s in line.spans
    ]


@stage
def provider(path):
    from marker.providers.pdf import PdfProvider

    p = PdfProvider(str(path), {"keep_chars": True})
    strict = PdfProvider(str(path), {"force_ocr": True})
    ids = list(p.page_range)
    pages = []
    for i, low, high in zip(ids, p.get_images(ids, 96), p.get_images(ids, 192)):
        lines = p.page_lines.get(i, [])
        pages.append({
            "bbox": p.get_page_bbox(i).polygon,
            "ocr_bbox": strict.get_page_bbox(i).polygon,
            "lines": [{"polygon": ln.line.polygon.polygon, "spans": spans_of(ln)} for ln in lines],
            "chars": [[[[c.text, c.idx, c.polygon.polygon] for c in s] for s in ln.chars] for ln in lines],
            "refs": [asdict(r) for r in p.get_page_refs(i)],
            "images": [image_sum(low), image_sum(high)],
        })
    return pages


@stage
def images(path):
    """Image files as Marker gets them, by its choice of provider."""
    from marker.providers.registry import provider_from_filepath

    provider = provider_from_filepath(str(path))
    assert provider.__name__ == "ImageProvider", provider.__name__
    try:
        p = provider(str(path))
        low, high = image_sum(p.get_images([0], 96)[0]), image_sum(p.get_images([0], 192)[0])
        frames = getattr(p.images[0], "n_frames", 1)
        return {"bbox": p.get_page_bbox(0).polygon, "frames": frames, "images": [low, high]}
    except Exception as e:
        return {"error": str(e)}


# Fields of a block that some step sets, with their value when none did.
BLOCK_FIELDS = {
    "text_extraction_method": None, "structure": None, "ignore_for_output": False, "removed": False, "html": None,
    "has_continuation": False, "blockquote": False, "blockquote_level": 0, "heading_level": None,
    "list_indent_level": 0, "code": None, "has_superscript": False, "ref": None, "description": None,
}


def block_state(block):
    out = {"polygon": block.polygon.polygon, "source": block.source}
    for name, default in BLOCK_FIELDS.items():
        value = getattr(block, name, default)
        if name == "code" and isinstance(value, bool):
            continue  # spans have a flag of that name
        if value != default:
            out[name] = [str(v) for v in value] if name == "structure" else value
    data = block.metadata
    if data and (data.llm_request_count or data.llm_error_count or data.llm_tokens_used):
        out["llm"] = [data.llm_request_count, data.llm_error_count, data.llm_tokens_used]
    return out


@functools.cache
def model_dict():
    from marker.models import create_model_dict

    return create_model_dict()


@functools.cache
def converter(config, renderer="markdown.MarkdownRenderer"):
    from marker.util import strings_to_classes

    config = json.loads(config)
    service = config.get("llm_service")
    kind = strings_to_classes([config.get("converter_cls", "marker.converters.pdf.PdfConverter")])[0]
    return kind(model_dict(), renderer=f"marker.renderers.{renderer}", config=config, llm_service=service)


def make_cells(document, parse):
    """Gives every second table cells in place of its HTML, which this version
    of Marker never does itself, though its steps still handle such tables."""
    from marker.schema import BlockTypes
    from marker.schema.polygon import PolygonBox

    kinds = (BlockTypes.Table, BlockTypes.Form, BlockTypes.TableOfContents)
    tables = [(page, block) for page in document.pages for block in page.contained_blocks(document, kinds)]
    for i, (page, block) in enumerate(tables):
        if i % 2 == 0:
            continue
        try:
            cells = parse(block.html or "", block, page)
        except ValueError:
            continue
        if not cells:
            continue
        x0, y0, x1, y1 = block.polygon.bbox
        rows, columns = max(c.row_id + c.rowspan for c in cells), max(c.col_id + c.colspan for c in cells)
        block.structure = []
        for cell in cells:
            row, column = cell.row_id, cell.col_id
            if i % 4 == 1:
                w, h = (x1 - x0) / columns, (y1 - y0) / rows
                box = [x0 + column * w, y0 + row * h, x0 + (column + 1) * w, y0 + (row + 1) * h]
            else:
                w, h = (x1 - x0) / rows / 4, (y1 - y0) / columns
                column = columns - 1 - column if i % 8 == 3 else column
                box = [x0 + row * w, y0 + column * h, x0 + (row + 1) * w, y0 + (column + 1) * h]
            cell.polygon = PolygonBox.from_bbox(box)
            page.add_full_block(cell)
            block.add_structure(cell)
        block.html = None


def without_images(block):
    """A JSON block with checksums for its pictures."""
    import zlib

    if block.get("images"):
        block["images"] = {k: zlib.crc32(v.encode()) for k, v in block["images"].items()}
    for child in block.get("children") or block.get("blocks") or []:
        without_images(child)
    return block


def document(path, **config):
    """What every step changes, then all output formats."""
    from marker.builders.document import DocumentBuilder
    from marker.builders.structure import StructureBuilder
    from marker.renderers.chunk import ChunkRenderer
    from marker.renderers.html import HTMLRenderer
    from marker.renderers.json import JSONRenderer
    from marker.renderers.markdown import MarkdownRenderer
    from marker.renderers.ocr_json import OCRJSONRenderer

    conv, steps, last = converter(json.dumps(config)), [], {}

    def after(name, doc):
        changed = {}
        for page in doc.pages:
            for block in [page, *page.children]:
                key = f"/page/{page.page_id}" if block is page else str(block.id)
                state = block_state(block)
                if last.get(key) != state:
                    last[key] = changed[key] = state
        steps.append({"step": name, "changed": changed})

    class Watched:
        def __init__(self, step, name):
            self.step, self.name = step, name

        def __call__(self, doc):
            self.step(doc)
            after(self.name, doc)
            if self.name == "TableProcessor" and with_llm:
                make_cells(doc, next(p for p in own if hasattr(p, "parse_html_table")).parse_html_table)
                after("cells", doc)

    with_llm = "llm_service" in config
    build, group = DocumentBuilder.__call__, StructureBuilder.__call__

    def watched_build(self, *args, **kwargs):
        doc = build(self, *args, **kwargs)
        after("DocumentBuilder", doc)
        return doc

    def watched_group(self, doc):
        group(self, doc)
        after("StructureBuilder", doc)

    own = conv.processor_list
    DocumentBuilder.__call__, StructureBuilder.__call__ = watched_build, watched_group
    names = [type(p).__name__ for p in own]
    conv.processor_list = [
        Watched(p, n) for p, n in zip(own, names) if n != "DebugProcessor" and (with_llm or not n.startswith("LLM"))
    ]
    try:
        doc = conv.build_document(str(path))
    finally:
        DocumentBuilder.__call__, StructureBuilder.__call__, conv.processor_list = build, group, own
    text = MarkdownRenderer(conv.config)(doc)
    return {
        "steps": steps,
        "markdown": text.markdown,
        "images": [[name, *image_sum(image)] for name, image in text.images.items()],
        "metadata": text.metadata,
        "html": HTMLRenderer(conv.config)(doc).html,
        "json": without_images(JSONRenderer(conv.config)(doc).model_dump(mode="json", exclude={"metadata"})),
        "chunks": without_images(ChunkRenderer(conv.config)(doc).model_dump(mode="json", exclude={"metadata"})),
        "ocr_json": OCRJSONRenderer(conv.config)(doc).model_dump(mode="json", exclude={"metadata"}),
    }


@stage
def no_ocr(path):
    return document(path, mode="no_ocr")


@stage
def fast(path):
    return document(path, mode="fast")


@stage
def configs(path):
    """The outputs with each of the settings in configs.json. Messages about
    bad settings are not compared, only that there is one."""
    out = []
    for config in json.loads(Path(__file__).with_name("configs.json").read_text()):
        converter.cache_clear()
        try:
            result = document(path, **config)
            del result["steps"]
        except Exception:
            result = {"error": True}
        out.append({"settings": config, **result})
    return out


@stage
def balanced(path):
    return document(path, mode="balanced")


@stage
def vllm(path):
    return document(path, mode="vllm")


@stage
def table(path):
    return document(path, mode="fast", converter_cls="marker.converters.table.TableConverter")


@stage
def table_balanced(path):
    return document(path, mode="balanced", converter_cls="marker.converters.table.TableConverter")


@stage
def ocr(path):
    return document(path, mode="fast", converter_cls="marker.converters.ocr.OCRConverter")


@stage
def ocr_balanced(path):
    return document(path, mode="balanced", converter_cls="marker.converters.ocr.OCRConverter")


def picture_sum(match):
    import base64
    import zlib
    from io import BytesIO

    from PIL import Image

    data = base64.b64decode(match.group(1))
    try:
        found = image_sum(Image.open(BytesIO(data)).convert("RGB"))
    except Exception:
        found = zlib.crc32(data)
    return ";" + json.dumps(found, separators=(",", ":"))


@stage
def html(path):
    """The HTML that an office file or a book becomes, with checksums for
    images."""
    import re

    import weasyprint
    from marker.providers.registry import provider_from_ext

    class Seen(BaseException):
        pass

    def see(string=None, **_):
        raise Seen(string)

    weasyprint.HTML = see
    try:
        provider_from_ext(str(path))(str(path))
    except Seen as seen:
        return {"html": re.sub(r";base64,([A-Za-z0-9+/=]+)", picture_sum, seen.args[0])}
    except Exception as e:
        return {"error": str(e.__cause__)}


@stage
def debug(path):
    """Every block with all its data, as the debug processor writes them."""
    import tempfile

    from marker.converters.pdf import PdfConverter
    from marker.models import create_model_dict

    with tempfile.TemporaryDirectory() as folder:
        config = {"mode": "no_ocr", "debug_json": True, "debug_data_folder": folder}
        document = PdfConverter(create_model_dict(), config=config).build_document(str(path))
        pages = json.loads((Path(document.debug_data_path) / "blocks.json").read_text())
        for block in (block for page in pages for block in page["children"]):
            block["formats"] = sorted(block.get("formats") or [])  # a set, in a random order
        return pages


@stage
def llm(path):
    return document(path, **json.loads(os.environ["LLM_CONFIG"]))


def css_value(value):
    """A value of a style as JSON. Sets are in any order."""
    from tinycss2.color4 import Color
    from weasyprint.css.properties import Dimension
    from weasyprint.images import Gradient

    if isinstance(value, Dimension):
        return f"{float(value.value)}{value.unit or ''}"
    if isinstance(value, Color):
        return ["color", value.space, *(None if c is None else float(c) for c in value.coordinates), float(value.alpha)]
    if isinstance(value, Gradient):
        colors = [css_value(color) for color in value.colors]
        line = [getattr(value, name, None) for name in ("direction_type", "direction", "shape", "size", "center")]
        return [type(value).__name__, colors, css_value(value.stop_positions), value.repeating, css_value(line)]
    if isinstance(value, set):
        return sorted(value)
    if isinstance(value, (tuple, list)):
        if len(value) == 2 and value[0] in ("linear-gradient", "radial-gradient"):
            return css_value(value[1])
        return [css_value(v) for v in value]
    if isinstance(value, bool) or value is None:
        return value
    return float(value) if isinstance(value, (int, float)) else str(value)[:80]


def tree(element):
    if not isinstance(element.tag, str):
        return "<!>"
    children = [element.text or ""]
    for child in element:
        children += [tree(child), child.tail or ""]
    return [element.tag, dict(sorted(element.attrib.items())), [c for c in children if c]]


@stage
def styles(path):
    """The tree of a page, and what its style sheets give to each element."""
    import weasyprint
    from weasyprint.css import get_all_computed_styles
    from weasyprint.css.properties import INITIAL_VALUES
    from weasyprint.css.targets import TargetCollector

    page, extra = web_page(path)
    get = get_all_computed_styles(page, extra, target_collector=TargetCollector())
    ids = {element: i for i, element in enumerate(page.etree_element.iter())}
    out = []
    for element, pseudo in sorted(get._computed_styles, key=lambda key: (ids[key[0]], key[1] or "")):
        style = get(element, pseudo)
        # WeasyPrint looks properties up by name; the order means nothing.
        values = {name: style[name] for name in sorted(INITIAL_VALUES)}
        values = {name: css_value(value) for name, value in values.items()}
        values = {name: value for name, value in values.items() if value != css_value(INITIAL_VALUES[name])}
        out.append([element.tag, pseudo, values])
    return {"tree": tree(page.etree_element), "styles": out}


@stage
def dom(path):
    """The tree of a page."""
    return {"tree": tree(web_page(path)[0].etree_element)}


def web_page(path):
    """The page that a file becomes, and the styles that Marker adds."""
    import weasyprint
    from marker.providers.registry import provider_from_ext
    from marker.providers.utils import safe_weasyprint_url_fetcher

    if path.suffix == ".html":
        text = path.read_text(encoding="utf-8", errors="replace")
        # Marker's fetcher, or pages would load fonts from the network.
        page = weasyprint.HTML(string=text, url_fetcher=safe_weasyprint_url_fetcher)
        return page, [weasyprint.CSS(string=EXTRA_CSS)]

    class Seen(BaseException):
        pass

    def see(self, target, stylesheets):
        raise Seen(self, stylesheets)

    write_pdf, weasyprint.HTML.write_pdf = weasyprint.HTML.write_pdf, see
    try:
        provider_from_ext(str(path))(str(path))
    except Seen as seen:
        return seen.args
    finally:
        weasyprint.HTML.write_pdf = write_pdf


def weasy_document(path):
    """What WeasyPrint has before layout: its context and the root box."""
    import weasyprint
    from weasyprint.css.counters import CounterStyle
    from weasyprint.document import Document
    from weasyprint.formatting_structure.build import build_formatting_structure
    from weasyprint.text.fonts import FontConfiguration

    page, styles = web_page(path)
    options = {**weasyprint.DEFAULT_OPTIONS, "stylesheets": styles}
    counters = CounterStyle()
    context = Document._build_layout_context(page, FontConfiguration(), counters, options)
    root = build_formatting_structure(
        page.etree_element, context.style_for, context.get_image_from_uri, page.base_url, context.target_collector,
        counters, context.footnotes)
    return page, context, root


SIDES = ("top", "right", "bottom", "left")
BOX_STYLE = ("display", "position", "float", "white_space", "margin_top", "width", "border_collapse")


def border_lines(grid):
    return [[[style, float(width), css_value(color)] for _, (style, width, color) in row] for row in grid]


def box_tree(box, details):
    """A box and what is in it. `details` adds more to each box."""
    from weasyprint.formatting_structure import boxes
    from weasyprint.layout.absolute import AbsolutePlaceholder

    if isinstance(box, AbsolutePlaceholder):
        box = box._box
    out = {"type": type(box).__name__, "tag": box.element_tag}
    if box.leading_collapsible_space or box.trailing_collapsible_space:
        out["spaces"] = [bool(box.leading_collapsible_space), bool(box.trailing_collapsible_space)]
    if isinstance(box, boxes.TextBox):
        out["text"] = box.text
    if isinstance(box, boxes.ReplacedBox):
        out["image"] = [None if v is None else float(v) for v in box.replacement.get_intrinsic_size(1, 16)]
    if isinstance(box, boxes.TableCellBox):
        out["cell"] = [getattr(box, "grid_x", 0), box.colspan, box.rowspan]
    if isinstance(box, boxes.TableBox):
        out["columns"] = [box_tree(group, details) for group in getattr(box, "column_groups", ())]
        grid = getattr(box, "collapsed_border_grid", None)
        out["borders"] = grid and [border_lines(part) for part in grid]
    if box.string_set:
        out["strings"] = [list(pair) for pair in box.string_set]
    if box.bookmark_label:
        out["bookmark"] = box.bookmark_label
    out.update(details(box))
    if not isinstance(box, (boxes.TextBox, boxes.ReplacedBox)):
        out["children"] = [box_tree(child, details) for child in box.children]
    return out


@stage
def boxes(path):
    """The boxes of a page before layout."""
    _, context, root = weasy_document(path)

    def details(box):
        out = {"style": [css_value(box.style[name]) for name in BOX_STYLE]}
        if hasattr(box, "border_left_width"):
            out["border"] = [float(getattr(box, f"border_{side}_width")) for side in SIDES]
        return out

    footnotes = [box_tree(box, details) for box in context.footnotes]
    return {"root": box_tree(root, details), "footnotes": footnotes, "overflow": root.viewport_overflow}


def position(box, name):
    """A number of a box after layout; None if it is automatic or missing."""
    value = getattr(box, name, None)
    return None if value is None or isinstance(value, str) else float(value)


def background(box):
    found = getattr(box, "background", None)
    if found is None:
        return None
    layers = []
    for layer in found.layers:
        out = [layer.painting_area, layer.clipped_boxes]
        if layer.image is not None:
            out += [layer.size, layer.position, layer.repeat, layer.positioning_area]
        layers.append(out)
    # All numbers as floats, like the positions of boxes: it depends on the way to
    # a length whether Python has 0 or 0.0, and the PDF file does not show it.
    return [css_value(found.color), json.loads(json.dumps(layers, default=float), parse_int=float)]


def place(box):
    """Where a box is on its page."""
    from weasyprint.formatting_structure import boxes

    names = ["position_x", "position_y", "width", "height"]
    out = {"at": [position(box, name) for name in names]}
    if not isinstance(box, boxes.TextBox):
        for kind, name in (("margin", "margin_{}"), ("padding", "padding_{}"), ("border", "border_{}_width")):
            out[kind] = [position(box, name.format(side)) for side in SIDES]
    if isinstance(box, (boxes.TextBox, boxes.LineBox)):
        # Python has a whole 0 at times, which has no sign when it is negated.
        baseline = position(box, "baseline")
        out["baseline"] = baseline if baseline is None else baseline + 0.0
    if isinstance(box, boxes.TextBox):
        out["justified"] = position(box, "justification_spacing")
    if getattr(box, "background", None):
        out["background"] = background(box)
    return out


@stage
def layout(path):
    """Where all boxes are on all pages."""
    from weasyprint.layout import layout_document

    page, context, root = weasy_document(path)
    pages = []
    for new in layout_document(page, root, context):
        out = box_tree(new, place)
        if getattr(new, "canvas_background", None):
            out["canvas"] = background(type("Canvas", (), {"background": new.canvas_background}))
        pages.append(out)
    return {"pages": pages}


@stage
def pdf(path):
    """The objects of the file that a web page becomes, before compression."""
    import pydyf
    from PIL import Image

    def pixels(item):
        extra, data = item.extra, item.stream[0].data
        if extra["Filter"] == "/DCTDecode":
            return hashlib.md5(Image.open(io.BytesIO(data)).tobytes()).hexdigest()
        kind = 2 if extra["DecodeParms"].get("Colors") == 3 else 0
        header = struct.pack(">IIBBBBB", extra["Width"], extra["Height"], 8, kind, 0, 0, 0)
        chunks = [(b"IHDR", header), (b"IDAT", data), (b"IEND", b"")]
        png = b"\x89PNG\r\n\x1a\n" + b"".join(
            struct.pack(">I", len(c)) + n + c + struct.pack(">I", zlib.crc32(n + c)) for n, c in chunks)
        return hashlib.md5(Image.open(io.BytesIO(png)).tobytes()).hexdigest()

    def describe(item):
        if not isinstance(item, pydyf.Stream):
            return item.data.decode("latin-1")
        extra = item.extra
        kept = pydyf.Dictionary({k: v for k, v in extra.items() if k not in ("Filter", "DecodeParms", "Length1")})
        if extra.get("Subtype") == "/Image":
            content = pixels(item)
        elif "Length1" in extra or extra.get("Subtype") == "/OpenType":
            content = "font"
        else:
            content = b"\n".join(map(pydyf._to_bytes, item.stream)).decode("latin-1").split("\n")
        return [kept.data.decode("latin-1"), content]

    page, styles = web_page(path)
    out = []
    page.write_pdf(stylesheets=styles, finisher=lambda _, pdf: out.extend(map(describe, pdf.objects[1:])))
    if path.suffix != ".html":
        # Names of images come from files that were compressed on the way.
        names = {}
        name = lambda match: names.setdefault(match[0], f"image{len(names)}")
        out = json.loads(re.sub(r"\bi[0-9a-f]{33}\b", name, json.dumps(out)))
    return {"objects": out}


@stage
def fonts(path):
    """The font files in the PDF that a web page becomes, for parity/fonts.sh."""
    import pydyf

    page, styles = web_page(path)
    out = []
    page.write_pdf(stylesheets=styles, finisher=lambda _, pdf: out.extend(
        item.stream[0].hex() for item in pdf.objects[1:]
        if isinstance(item, pydyf.Stream) and ("Length1" in item.extra or item.extra.get("Subtype") == "/OpenType")))
    return {"fonts": out}


# What Marker adds to pages, without the font.
EXTRA_CSS = """
body { font-family: GoNotoCurrent-Regular, sans-serif; font-variant-ligatures: none;
  font-feature-settings: "liga" 0; text-rendering: optimizeLegibility; }
"""


def run_one(job):
    name, pdf, out = job
    out.parent.mkdir(parents=True, exist_ok=True)
    try:
        value = STAGES[name](pdf)
    except Exception as e:
        value = {"error": str(e)}
    out.write_text(json.dumps(value, ensure_ascii=False, default=lambda o: o.tolist()))


def main():
    name, source, dest = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    paths = [p for p in source.rglob("*") if p.is_file()]
    jobs = [(name, p, dest / (str(p.relative_to(source)).removesuffix(".pdf") + ".json")) for p in paths]
    jobs.sort(key=lambda job: -job[1].stat().st_size)  # long documents first
    # PDFium's answers can depend on the documents a process opened before
    alone = 1 if os.environ.get("PARITY_ALONE") else None
    workers = int(os.environ.get("PARITY_JOBS", "4"))
    with ProcessPoolExecutor(workers, mp_context=get_context("spawn"), max_tasks_per_child=alone) as pool:
        done = [pool.submit(run_one, job) for job in jobs]
        wait(done)
    # A file on which Python crashes takes the others with it.
    left = [job for job, future in zip(jobs, done) if isinstance(future.exception(), BrokenProcessPool)]
    for future in done:
        if future.exception() and not isinstance(future.exception(), BrokenProcessPool):
            raise future.exception()

    def try_alone(job):
        with ProcessPoolExecutor(1, mp_context=get_context("spawn")) as pool:
            try:
                pool.submit(run_one, job).result()
            except BrokenProcessPool:
                job[2].write_text(json.dumps({"error": "Python crashed"}))

    with ThreadPoolExecutor(workers) as threads:
        list(threads.map(try_alone, left))


if __name__ == "__main__":
    main()
