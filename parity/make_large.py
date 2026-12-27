"""Large files that Python converts, for parity/memory.py: scans in several
formats, a large PDF page, and office files and pages with large tables.

  python parity/make_large.py <folder>
"""
import io
import sys
import zipfile
from pathlib import Path

import openpyxl
from PIL import Image, ImageDraw, ImageFont

Image.MAX_IMAGE_PIXELS = None
out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
A0 = (9933, 14043)


def page(mode, size):
    """A page with some lines of text."""
    color = {"1": 1, "L": 255, "RGB": (250, 248, 240), "CMYK": (0, 2, 8, 0), "P": 0}[mode]
    ink = {"1": 0, "L": 20, "RGB": (20, 20, 60), "CMYK": (0, 0, 0, 240), "P": 1}[mode]
    image = Image.new(mode, size, color)
    if mode == "P":
        image.putpalette([255, 255, 255, 0, 0, 0] + [0] * 762)
    draw = ImageDraw.Draw(image)
    height = size[1] // 60
    font = ImageFont.load_default(height)
    for i, text in enumerate(["Plan of the first floor", "Scale one to fifty, all lengths in millimetres", "Drawn by hand and checked twice"]):
        draw.text((size[0] // 10, size[1] // 10 + 3 * i * height), text, ink, font=font)
    draw.rectangle([size[0] // 5, size[1] // 2, size[0] // 2, size[1] * 3 // 4], outline=ink, width=height // 6)
    return image


page("L", A0).save(out / "a0-gray.tif", compression="tiff_adobe_deflate", dpi=(300, 300))
page("RGB", A0).save(out / "a0-rgb.tif", compression="tiff_lzw", dpi=(300, 300))
page("1", A0).save(out / "a0-fax.tif", compression="group4", dpi=(300, 300))
page("CMYK", (7000, 9900)).save(out / "a1-cmyk.tif", compression="tiff_lzw")
page("RGB", (12000, 9000)).save(out / "108mp.jpg", quality=85)
page("RGB", (12000, 9000)).save(out / "108mp-progressive.jpg", quality=85, progressive=True)
page("L", (16000, 12000)).save(out / "192mp-gray.jpg", quality=85)
page("RGB", (12000, 9000)).save(out / "108mp.png", compress_level=1)
page("1", (20000, 19000)).save(out / "380mp-bits.png")
page("RGB", (12000, 9000)).save(out / "108mp.webp", quality=60, method=0)
page("RGB", (12000, 9000)).save(out / "108mp.bmp")
page("P", (12000, 9000)).save(out / "108mp.gif")
page("RGB", (8000, 6000)).save(out / "48mp.jp2", irreversible=True, quality_mode="rates", quality_layers=[40])
page("RGB", (5000, 5000)).save(out / "page-5000pt.pdf", resolution=72)

book = openpyxl.Workbook()
book.active["A1"], book.active.cell(300, 100).value = "first", "last"
book.save(out / "far-corner.xlsx")
(out / "wide-cells.html").write_text(
    "<table>" + "".join(f"<tr><td colspan=700>row {i}</td><td>x</td></tr>" for i in range(1500)) + "</table>")
data = io.BytesIO()
page("RGB", (9000, 7000)).save(data, "PNG", compress_level=1)
RELATIONS = "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'>{}</Relationships>"
OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
WORD = "xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'"
DRAWING = "http://schemas.openxmlformats.org/drawingml/2006"
with zipfile.ZipFile(out / "63mp-picture.docx", "w", zipfile.ZIP_DEFLATED) as file:
    file.writestr("[Content_Types].xml", """<Types xmlns='http://schemas.openxmlformats.org/package/2006/content-types'>
<Default Extension='rels' ContentType='application/vnd.openxmlformats-package.relationships+xml'/><Default Extension='png' ContentType='image/png'/>
<Override PartName='/word/document.xml' ContentType='application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml'/></Types>""")
    file.writestr("_rels/.rels", RELATIONS.format(f"<Relationship Id='r1' Type='{OFFICE}/officeDocument' Target='word/document.xml'/>"))
    file.writestr("word/_rels/document.xml.rels", RELATIONS.format(f"<Relationship Id='r1' Type='{OFFICE}/image' Target='media/a.png'/>"))
    file.writestr("word/media/a.png", data.getvalue())
    file.writestr("word/document.xml", f"""<w:document {WORD}><w:body><w:p><w:r><w:t>A document with a large picture.</w:t></w:r></w:p><w:p><w:r><w:drawing>
<wp:inline xmlns:wp='{DRAWING}/wordprocessingDrawing'><wp:docPr id='1' name='a'/><a:graphic xmlns:a='{DRAWING}/main'><a:graphicData><pic:pic xmlns:pic='{DRAWING}/picture'>
<pic:blipFill><a:blip r:embed='r1' xmlns:r='{OFFICE}'/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>""")
