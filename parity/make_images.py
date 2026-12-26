"""Make images in every format and colour mode that Marker reads, from PDFs.

  python parity/make_images.py <folder with PDFs> <output folder>
"""
import random
import sys
from pathlib import Path

import pypdfium2 as pdfium
from PIL import Image, ImageOps

source, dest = Path(sys.argv[1]), Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
rng = random.Random(3)
pages = []
for path in sorted(source.glob("*.pdf"))[:8]:
    page = pdfium.PdfDocument(path)[0]
    scale = min(rng.choice([100, 150, 200]) / 72, 1700 / page.get_width())
    pages.append(page.render(scale=scale).to_pil().convert("RGB"))


def variant(i):
    """A page, or a part of one under the size below which Marker enlarges."""
    page = pages[i % len(pages)]
    if i % 2:
        w, h = rng.randint(300, 700), rng.randint(200, 900)
        x, y = rng.randint(0, page.width - 300), rng.randint(0, page.height // 3)
        page = page.crop((x, y, min(x + w, page.width), min(y + h, page.height)))
    return page


def alpha(image):
    image = image.convert("RGBA")
    image.putalpha(ImageOps.invert(image.convert("L")).point(lambda v: min(255, v + rng.choice([0, 60, 255]))))
    return image


modes = {
    "rgb": lambda im: im, "l": lambda im: im.convert("L"), "1": lambda im: im.convert("1"), "rgba": alpha,
    "la": lambda im: alpha(im).convert("LA"), "p": lambda im: im.quantize(37), "p2": lambda im: im.quantize(3),
    "cmyk": lambda im: im.convert("CMYK"), "i16": lambda im: im.convert("L").convert("I").point(lambda v: v * 211 + 5).convert("I;16"),
    "ycbcr": lambda im: im.convert("YCbCr"), "tint": lambda im: Image.merge("RGB", [im.getchannel(0), im.getchannel(1).point(lambda v: v // 2 + 90), im.getchannel(2).point(lambda v: 255 - v // 3)]),
}
plans = [
    ("png", ["rgb", "l", "1", "rgba", "la", "p", "p2", "i16", "tint"], [{}, {"transparency": 0}]),
    ("jpg", ["rgb", "l", "cmyk", "tint"], [{}, {"quality": 40, "progressive": True}, {"quality": 95, "subsampling": 0}, {"subsampling": 1, "restart_marker_blocks": 7}, {"exif": b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"}]),
    ("gif", ["rgb", "l", "1", "p", "rgba", "p2"], [{}, {"interlace": 0}]),
    ("webp", ["rgb", "rgba", "tint", "l"], [{}, {"lossless": True}, {"quality": 30, "method": 2}]),
    ("bmp", ["rgb", "l", "1", "p", "rgba"], [{}]),
    ("tif", ["rgb", "l", "1", "rgba", "la", "p", "cmyk", "i16", "ycbcr", "tint"], [{}, {"compression": "tiff_lzw"}, {"compression": "tiff_deflate"}, {"compression": "packbits"}]),
    ("tif", ["1"], [{"compression": "group4"}, {"compression": "group3"}]),
    ("tif", ["rgb", "l"], [{"compression": "jpeg"}, {"compression": "tiff_adobe_deflate", "tiffinfo": {317: 2}}]),
    ("ico", ["rgb", "rgba"], [{}]),
]
count = 0
for extension, names, settings in plans:
    for name in names:
        for n, options in enumerate(settings):
            image = modes[name](variant(count))
            if extension == "ico":
                image = image.resize((256, 256))
            if "transparency" in options and name not in ("p", "p2", "l", "rgb"):
                continue
            if name == "rgb" and "transparency" in options:
                options = {"transparency": (255, 255, 255)}
            count += 1
            try:
                image.save(dest / f"{count:03}-{name}-{n}.{extension}", **options)
            except (OSError, ValueError, KeyError) as e:
                print(extension, name, options, e)
                (dest / f"{count:03}-{name}-{n}.{extension}").unlink(missing_ok=True)

# several frames, the first of them smaller than the picture
frames = [variant(i).resize((400, 500)) for i in (0, 1, 2)]
frames[0].save(dest / "900-frames.gif", save_all=True, append_images=frames[1:])
frames[0].save(dest / "901-frames.webp", save_all=True, append_images=frames[1:])
frames[0].save(dest / "902-frames.tif", save_all=True, append_images=frames[1:])
frames[0].save(dest / "903-frames.png", save_all=True, append_images=frames[1:])
(dest / "910-cut.jpg").write_bytes((dest / "010-rgb-0.jpg").read_bytes()[:20000] if (dest / "010-rgb-0.jpg").exists() else b"\xff\xd8\xff\xe0")
(dest / "911-text.png").write_bytes(b"no image")
pages[0].save(dest / "912-wrong-name.jpg", format="PNG")
print(len(list(dest.iterdir())), "files")
