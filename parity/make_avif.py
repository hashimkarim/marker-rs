"""Write AVIF files with Pillow from the pages of PDF files, with all kinds of
settings and sizes."""

import random
import sys
from pathlib import Path

import pypdfium2
from PIL import Image

random.seed(1)
source, out = map(Path, sys.argv[1:])
pages = []
for path in sorted(source.rglob("*.pdf")):
    pages.append(pypdfium2.PdfDocument(path)[0].render(scale=1).to_pil().convert("RGB"))
for i in range(120):
    page = random.choice(pages)
    size = random.randint(1, 300), random.randint(1, 300)
    at = random.randint(0, 200), random.randint(0, 200)
    image = page.crop((*at, at[0] + size[0], at[1] + size[1]))
    noise = Image.effect_noise(size, 80)
    if i % 2:
        image = Image.merge("RGB", [noise, image.getchannel("G"), noise.rotate(180)])
    mode = random.choice(["RGB", "RGB", "RGBA", "L", "LA"])
    if mode.endswith("A"):
        image = image.convert(mode)
        image.putalpha(noise)
    image.convert(mode).save(
        out / f"pillow_{i:03}-{mode}.avif", quality=random.choice([10, 50, 75, 100]), speed=9,
        subsampling=random.choice(["4:2:0", "4:2:2", "4:4:4", "4:0:0"]), range=random.choice(["full", "limited"]))
