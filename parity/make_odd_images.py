"""Make image files in layouts that few programs write, for the decoders.

  python parity/make_odd_images.py <folder with PDFs> <output folder>
"""
import random
import struct
import sys
import zlib
from pathlib import Path

import numpy as np
import pypdfium2 as pdfium
from PIL import Image, TiffImagePlugin

source, dest = Path(sys.argv[1]), Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
rng = random.Random(5)
pages = [pdfium.PdfDocument(p)[0].render(scale=1.1).to_pil().convert("RGB") for p in sorted(source.glob("*.pdf"))[:8]]
count = 0


def picture():
    """A piece of a page with some colour in it."""
    global count
    page = pages[count % len(pages)]
    w, h = rng.randint(90, 330), rng.randint(60, 260)
    x, y = rng.randint(20, page.width - w), rng.randint(20, page.height - h)
    a = np.array(page.crop((x, y, x + w, y + h))).astype(int)
    yy, xx = np.mgrid[:h, :w]
    a[..., 0] = np.clip(a[..., 0] - xx // 3, 0, 255)
    a[..., 2] = np.clip(a[..., 2] - yy // 2, 0, 255)
    return Image.fromarray(a.astype(np.uint8))


def out(name, extension, data=None):
    global count
    count += 1
    path = dest / f"{count:03}-{name}.{extension}"
    if data is not None:
        path.write_bytes(data)
    return path


# BMP -----------------------------------------------------------------------
def bmp(w, h, bits, pixels, palette=b"", compression=0, masks=b"", size=40, top_down=False, colors=0):
    if size == 12:
        head = struct.pack("<IHHHH", 12, w, h, 1, bits)
    else:
        head = struct.pack("<IiiHHIIiiII", size, w, -h if top_down else h, 1, bits, compression, len(pixels), 2835, 2835, colors, 0)
        head += (masks if size > 40 else b"").ljust(size - 40, b"\0")
        head += masks if size == 40 else b""
    offset = 14 + len(head) + len(palette)
    return struct.pack("<2sIHHI", b"BM", offset + len(pixels), 0, 0, offset) + head + palette + pixels


def rows(a, w_bytes, flip=True):
    pad = -w_bytes % 4
    lines = [bytes(r) + b"\0" * pad for r in a]
    return b"".join(reversed(lines) if flip else lines)


def packed(a, bits):
    """Rows of small numbers, highest bits first."""
    lines = []
    for row in a:
        line = "".join(format(v, f"0{bits}b") for v in row)
        line += "0" * (-len(line) % 8)
        lines.append(int(line, 2).to_bytes(len(line) // 8, "big"))
    return lines


def pack16(a, r, g, b, shifts):
    a = a.astype(int)
    v = (a[..., 0] >> 8 - r) << shifts[0] | (a[..., 1] >> 8 - g) << shifts[1] | (a[..., 2] >> 8 - b) << shifts[2]
    return v.astype("<u2")


for top_down in (False, True):
    a = np.array(picture()); h, w = a.shape[:2]
    v = pack16(a, 5, 5, 5, (10, 5, 0))
    out("bgr15", "bmp", bmp(w, h, 16, rows([r.tobytes() for r in v], w * 2, not top_down), top_down=top_down))
    v = pack16(a, 5, 6, 5, (11, 5, 0))
    m = struct.pack("<III", 0xF800, 0x7E0, 0x1F)
    out("bgr16", "bmp", bmp(w, h, 16, rows([r.tobytes() for r in v], w * 2, not top_down), compression=3, masks=m, top_down=top_down))
    out("bgr24", "bmp", bmp(w, h, 24, rows([r[:, ::-1].tobytes() for r in a], w * 3, not top_down), top_down=top_down))
for masks, order in [((0xFF0000, 0xFF00, 0xFF, 0), "BGRA"), ((0xFF0000, 0xFF00, 0xFF, 0xFF000000), "BGRA"), ((0xFF, 0xFF00, 0xFF0000, 0xFF000000), "RGBA"),
                     ((0xFF000000, 0xFF0000, 0xFF00, 0xFF), "ABGR"), ((0xFF000000, 0xFF0000, 0xFF00, 0), "ABGR"), ((0xFF000000, 0xFF00, 0xFF, 0xFF0000), "BGAR"),
                     ((0, 0, 0, 0), "BGRA"), ((0xFF000000, 0xFF00, 0xFF, 0), "BGAR"), ((0xFF00, 0xFF, 0xFF0000, 0), "BGRA")]:
    im = picture(); im.putalpha(im.convert("L"))
    a = np.array(im)[..., ["RGBA".index(c) for c in order]]
    out("bits32", "bmp", bmp(*im.size, 32, rows([r.tobytes() for r in a], 0), compression=3, masks=struct.pack("<IIII", *masks), size=rng.choice([56, 108, 124])))
for bits, gray in [(8, False), (4, False), (1, False), (8, True), (4, True), (1, True)]:
    for size in (40, 12):
        q = picture()
        n = 1 << bits
        if gray:
            a = (np.array(q.convert("L")) >> 8 - bits).astype(int)
            table = [(255 * (i > 0),) * 3 if n == 2 else (i,) * 3 for i in range(n)]
        else:
            q = q.quantize(n)
            a = np.array(q)
            table = (q.getpalette() + [0] * 768)[:n * 3]
            table = [tuple(table[i:i + 3]) for i in range(0, n * 3, 3)]
        palette = b"".join(bytes(c[::-1]) + (b"\0" if size == 40 else b"") for c in table)
        lines = packed(a, bits)
        out(f"p{bits}{'g' if gray else ''}", "bmp", bmp(q.width, q.height, bits, rows(lines, len(lines[0])), palette, size=size))


def rle(a, is_rle4):
    data = b""
    for row in a[::-1]:
        x = 0
        while x < len(row):
            run = 1
            while x + run < len(row) and row[x + run] == row[x] and run < 255:
                run += 1
            if run > 3 or len(row) - x < 4:
                data += bytes([run, int(row[x]) * (17 if is_rle4 else 1)])
                x += run
            else:
                n = min(rng.randint(3, 11), len(row) - x)
                part = row[x:x + n]
                data += bytes([0, n])
                body = packed([list(part) + [0] * (n % 2)], 4)[0] if is_rle4 else bytes(part)
                data += body + b"\0" * (len(body) % 2)
                x += n
        data += b"\0\0"
    return data + b"\0\1"


for bits in (8, 4):
    for _ in range(2):
        q = picture().quantize(1 << bits); a = np.array(q)
        table = (q.getpalette() + [0] * 768)[:(1 << bits) * 3]
        palette = b"".join(bytes(table[i:i + 3][::-1]) + b"\0" for i in range(0, len(table), 3))
        data = rle(a, bits == 4)
        out(f"rle{bits}", "bmp", bmp(q.width, q.height, bits, data, palette, compression=1 if bits == 8 else 2))
        out(f"rle{bits}-cut", "bmp", bmp(q.width, q.height, bits, data[:len(data) // 2], palette, compression=1 if bits == 8 else 2))
a = np.array(picture()); h, w = a.shape[:2]
out("cut", "bmp", bmp(w, h, 24, rows([r.tobytes() for r in a], w * 3)[:-500]))
out("bits2", "bmp", bmp(w, h, 2, b"\0" * w * h))
out("jpegbmp", "bmp", bmp(w, h, 24, b"\0" * w * h * 3, compression=4))

# icons ---------------------------------------------------------------------
im = picture().resize((256, 256)); im.putalpha(im.convert("L"))
im.save(out("icon-bmp", "ico"), bitmap_format="bmp", sizes=[(48, 48), (128, 128), (32, 32)])
im.save(out("icon-png", "ico"), sizes=[(48, 48), (128, 128)])
for bits in (24, 8, 4, 1):
    q = picture().resize((60, 48)); w, h = q.size
    if bits == 24:
        body, palette = rows([r[:, ::-1].tobytes() for r in np.array(q)], w * 3), b""
    else:
        q = q.quantize(1 << bits)
        table = (q.getpalette() + [0] * 768)[:(1 << bits) * 3]
        palette = b"".join(bytes(table[i:i + 3][::-1]) + b"\0" for i in range(0, len(table), 3))
        lines = packed(np.array(q), bits)
        body = rows(lines, len(lines[0]))
    mask = rows(packed(np.array([[int(x > y) for x in range(w)] for y in range(h)]), 1), (w + 7) // 8)
    dib = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, bits, 0, 0, 0, 0, 0, 0) + palette + body + mask
    out(f"icon{bits}", "ico", struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHII", w, h, (1 << bits) % 256 if bits < 8 else 0, 0, 1, bits, len(dib), 22) + dib)


# Photoshop -----------------------------------------------------------------
def psd(mode, bits, planes, w, h, table=b"", compress=False):
    data = struct.pack(">4sH6xHIIHH", b"8BPS", 1, len(planes), h, w, bits, mode)
    data += struct.pack(">I", len(table)) + table
    resource = b"8BIM" + struct.pack(">HBBI", 1005, 0, 0, 16) + bytes(16)
    data += struct.pack(">I", len(resource)) + resource + struct.pack(">I", 0) + struct.pack(">H", compress)
    stride = (w + 7) // 8 if bits == 1 else w
    if not compress:
        return data + b"".join(planes)
    lines = [p[i:i + stride] for p in planes for i in range(0, len(p), stride)]
    coded = [pack_bits(line) for line in lines]
    return data + b"".join(struct.pack(">H", len(c)) for c in coded) + b"".join(coded)


def pack_bits(line):
    coded, x = b"", 0
    while x < len(line):
        run = 1
        while x + run < len(line) and line[x + run] == line[x] and run < 128:
            run += 1
        if run > 2:
            coded += bytes([257 - run, line[x]])
            x += run
        else:
            n = min(5, len(line) - x)
            coded += bytes([n - 1]) + line[x:x + n]
            x += n
    return coded


for compress in (False, True):
    im = picture(); w, h = im.size
    planes = lambda im: [c.tobytes() for c in im.split()]
    im4 = im.copy(); im4.putalpha(im.convert("L"))
    out("rgb", "psd", psd(3, 8, planes(im), w, h, compress=compress))
    out("rgba", "psd", psd(3, 8, planes(im4), w, h, compress=compress))
    out("rgb5", "psd", psd(3, 8, planes(im4) + planes(im)[:1], w, h, compress=compress))
    out("l", "psd", psd(1, 8, planes(im.convert("L")), w, h, compress=compress))
    out("cmyk", "psd", psd(4, 8, planes(im.convert("CMYK")), w, h, compress=compress))
    out("lab", "psd", psd(9, 8, planes(im), w, h, compress=compress))
    out("rgb16", "psd", psd(3, 16, planes(im) * 2, w, h, compress=False))
    out("bits", "psd", psd(0, 1, [im.convert("1").tobytes()], w, h, compress=compress))
    q = im.quantize(50)
    table = (q.getpalette() + [0] * 768)[:768]
    out("p", "psd", psd(2, 8, [q.tobytes()], w, h, bytes(table[0::3] + table[1::3] + table[2::3]), compress))

# JPEG 2000 -----------------------------------------------------------------
for mode in ("RGB", "RGBA", "L", "LA", "I;16", "YCbCr"):
    for options in ({}, {"irreversible": True, "quality_mode": "dB", "quality_layers": [38]}, {"no_jp2": True}, {"tile_size": (64, 64)}):
        im = picture()
        if mode == "I;16":
            im = im.convert("L").convert("I").point(lambda v: v * 200 + 7).convert("I;16")
        elif mode in ("RGBA", "LA"):
            im.putalpha(im.convert("L")); im = im.convert(mode)
        else:
            im = im.convert(mode)
        im.save(out(f"j2k-{mode.replace(';', '')}", "j2k" if options.get("no_jp2") else "jp2"), **options)


# TIFF ----------------------------------------------------------------------
def tiff(tags, parts, order="<", big=False, tiles=False):
    """One page; `parts` are its strips or tiles."""
    sizes = {1: "B", 3: "H", 4: "I", 5: "II", 7: "B", 16: "Q"}
    head = struct.pack(order + "2sHHHQ", b"MM" if order == ">" else b"II", 43, 8, 0, 16) if big else struct.pack(order + "2sHI", b"MM" if order == ">" else b"II", 42, 8)
    first, second = (324, 325) if tiles else (273, 279)
    tags = dict(tags); tags[first] = (4, [0] * len(parts)); tags[second] = (4, [len(p) for p in parts])
    entry, room = (20, 8) if big else (12, 4)
    start = len(head) + (8 if big else 2) + entry * len(tags) + (8 if big else 4)
    extra = b""

    def value(kind, values):
        return b"".join(struct.pack(order + sizes[kind], *(v if isinstance(v, tuple) else (v,))) for v in values)

    size = sum(len(value(*t)) + 1 for t in tags.values() if len(value(*t)) > room)
    at, offsets = start + size, []
    for p in parts:
        offsets.append(at); at += len(p)
    tags[first] = (4, offsets)
    body = struct.pack(order + ("Q" if big else "H"), len(tags))
    for tag in sorted(tags):
        kind, values = tags[tag]
        data = value(kind, values)
        body += struct.pack(order + ("HHQ" if big else "HHI"), tag, kind, len(values))
        if len(data) <= room:
            body += data.ljust(room, b"\0")
        else:
            body += struct.pack(order + ("Q" if big else "I"), start + len(extra)); extra += data + b"\0"
    body += struct.pack(order + ("Q" if big else "I"), 0)
    return head + body + extra.ljust(size, b"\0") + b"".join(parts)


def base(w, h, bits, photo, samples=1, compression=1, **more):
    tags = {256: (4, [w]), 257: (4, [h]), 258: (3, [bits] * samples), 259: (3, [compression]), 262: (3, [photo]), 277: (3, [samples]), 278: (4, [h])}
    tags.update({int(k[1:]): v for k, v in more.items()})
    return tags


reverse = lambda data: bytes(int(f"{b:08b}"[::-1], 2) for b in data)
for order in "<>":
    for bits in (1, 2, 4, 8):
        for photo in (0, 1, 3):
            im = picture(); w, h = im.size
            more = {}
            if photo == 3:
                q = im.quantize(1 << bits); a = np.array(q)
                table = (q.getpalette() + [0] * 768)[:3 << bits]
                more["t320"] = (3, [v * 257 for c in range(3) for v in table[c::3]])
            else:
                a = np.array(im.convert("L")) >> 8 - bits
            data = b"".join(packed(a, bits))
            order2 = rng.choice([1, 2])
            more["t266"] = (3, [order2])
            compression = rng.choice([1, 8, 32773])
            stride = len(data) // h
            coded = {1: data, 8: zlib.compress(data), 32773: b"".join(pack_bits(data[i:i + stride]) for i in range(0, len(data), stride))}[compression]
            out(f"b{bits}p{photo}f{order2}c{compression}", "tif", tiff(base(w, h, bits, photo, compression=compression, **more), [reverse(coded) if order2 == 2 else coded], order))
    for extra in ((), (0,), (1,), (2,), (0, 0), (2, 0)):
        for bits in (8, 16):
            if bits == 16 and len(extra) > 1:
                continue
            im = picture(); w, h = im.size
            a = np.array(im).astype(int)
            alpha = np.array(im.convert("L")).astype(int)[..., None]
            if extra[:1] == (1,):
                a = a * alpha // 255
            a = np.concatenate([a] + [alpha] * len(extra), axis=2)
            n = a.shape[2]
            a = a.astype(np.uint8) if bits == 8 else (a * 257 - 128).clip(0, 65535).astype(order + "u2")
            more = {"t338": (3, list(extra))} if extra else {}
            predictor = rng.choice([1, 2])
            b = a.copy()
            if predictor == 2:
                b[:, 1:] = (a[:, 1:].astype(int) - a[:, :-1].astype(int)) % (1 << bits)
            out(f"rgb{bits}e{''.join(map(str, extra))}p{predictor}", "tif", tiff(base(w, h, bits, 2, n, 8, t317=(3, [predictor]), **more), [zlib.compress(b.tobytes())], order, big=rng.random() < 0.3))
            tw, th = 64, 48
            tiles = []
            for y in range(0, h, th):
                for x in range(0, w, tw):
                    tile = np.zeros((th, tw, n), a.dtype); part = a[y:y + th, x:x + tw]; tile[:part.shape[0], :part.shape[1]] = part
                    tiles.append(tile.tobytes())
            tags = base(w, h, bits, 2, n, 1, t322=(4, [tw]), t323=(4, [th]), **more); del tags[278]
            out(f"rgb{bits}e{''.join(map(str, extra))}-tiles", "tif", tiff(tags, tiles, order, tiles=True))
            planes = [a[..., c].tobytes() for c in range(n)]
            out(f"rgb{bits}e{''.join(map(str, extra))}-planes", "tif", tiff(base(w, h, bits, 2, n, 1, t284=(3, [2]), **more), planes, order))
            out(f"rgb{bits}e{''.join(map(str, extra))}-planes8", "tif", tiff(base(w, h, bits, 2, n, 8, t284=(3, [2]), **more), [zlib.compress(p) for p in planes], order))
    for bits, form, dtype in ((16, 1, "u2"), (16, 2, "i2"), (32, 1, "u4"), (32, 2, "i4"), (32, 3, "f4")):
        for photo in (0, 1):
            im = picture().convert("L"); w, h = im.size
            a = (np.array(im).astype(float) * 3 - 200).clip(0 if form == 1 else -300, None).astype(order + dtype)
            compression = rng.choice([1, 8])
            out(f"wide{bits}f{form}p{photo}c{compression}", "tif", tiff(base(w, h, bits, photo, 1, compression, t339=(3, [form])), [zlib.compress(a.tobytes()) if compression == 8 else a.tobytes()], order))
    a = np.array(picture().convert("L")).astype(int) * 16; h, w = a.shape
    out("wide12", "tif", tiff(base(w, h, 12, 1), [b"".join(packed(a, 12))], order))
    for orientation in range(1, 9):
        im = picture(); w, h = im.size
        out(f"turned{orientation}", "tif", tiff(base(w, h, 8, 2, 3, 1, t274=(3, [orientation])), [im.tobytes()], order))
    for across, down in ((1, 1), (2, 1), (2, 2), (4, 2)):
        im = picture().convert("YCbCr"); w, h = im.size
        a = np.array(im).astype(int)
        full = np.pad(a, ((0, -h % down), (0, -w % across), (0, 0)), "edge")
        data = bytearray()
        for y in range(0, h, down):
            for x in range(0, w, across):
                block = full[y:y + down, x:x + across]
                data += bytes(block[..., 0].flatten().tolist()) + bytes(block[..., 1:].reshape(-1, 2).mean(0).astype(int).tolist())
        for more in ({}, {"t532": (5, [(16, 1), (235, 1), (128, 1), (240, 1), (128, 1), (240, 1)])}, {"t529": (5, [(2126, 10000), (7152, 10000), (722, 10000)])}):
            out(f"ycbcr{across}{down}", "tif", tiff(base(w, h, 8, 6, 3, 8, t530=(3, [across, down]), **more), [zlib.compress(bytes(data))], order))
for options in ({"compression": "group3"}, {"compression": "group4"}, {"compression": "tiff_ccitt"}, {"compression": "group3", "tiffinfo": {292: 1}}, {"compression": "group4", "strip_size": 900},
                {"compression": "group3", "tiffinfo": {292: 4}}, {"compression": "group4", "tiffinfo": {262: 0}}):
    for _ in range(2):
        options = dict(options)
        size = options.pop("strip_size", None)
        old = TiffImagePlugin.STRIP_SIZE
        TiffImagePlugin.STRIP_SIZE = size or old
        im = picture().convert("L").point(lambda v: 255 * (v > 170)).convert("1")
        im.save(out(options["compression"], "tif"), **options)
        TiffImagePlugin.STRIP_SIZE = old
for mode in ("RGB", "L", "CMYK", "YCbCr", "LAB"):
    for options in ({"compression": "jpeg", "quality": 60}, {"compression": "tiff_lzw", "tiffinfo": {317: 2}}, {"compression": "webp"}, {"compression": "zstd"}, {"compression": "lzma"}):
        path = out(f"{mode.lower()}-{options['compression']}", "tif")
        try:
            im = picture()
            (Image.merge("LAB", im.split()) if mode == "LAB" else im.convert(mode)).save(path, **options)
        except (OSError, ValueError, KeyError, RuntimeError) as e:
            path.unlink(missing_ok=True)

# cut files -----------------------------------------------------------------
im = picture()
for extension in ("png", "jpg", "gif", "webp", "tif", "jp2", "psd"):
    path = out("cut", extension)
    if extension == "psd":
        path.write_bytes(psd(3, 8, [c.tobytes() for c in im.split()], *im.size)[:-900])
    else:
        im.save(path)
        data = path.read_bytes()
        path.write_bytes(data[:len(data) * 2 // 3])
    data = path.read_bytes()
    out("header", extension, data[:19])
im.save(out("progressive-cut", "jpg"), progressive=True)
path = sorted(dest.glob("*progressive-cut.jpg"))[0]
path.write_bytes(path.read_bytes()[:-300])
data = (lambda p: (im.save(p), p.read_bytes()))(out("whole", "jpg"))[1]
out("no-end", "jpg", data[:-2])
out("rubbish-behind", "jpg", data + b"rubbish" * 50)
out("rubbish-inside", "jpg", data[:len(data) // 2] + bytes(rng.randbytes(60)) + data[len(data) // 2 + 60:])
data = (lambda p: (im.save(p), p.read_bytes()))(out("whole", "png"))[1]
out("bad-sum", "png", data[:len(data) - 20] + b"\1\2\3\4" + data[len(data) - 16:])
for bits, color in ((2, 0), (4, 0), (1, 0), (2, 3), (4, 3), (1, 3), (16, 4), (16, 6), (16, 2), (16, 0)):
    for interlace in (0, 1):
        n = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color]
        w, h = rng.randint(30, 120), rng.randint(20, 90)
        noise = np.random.default_rng(count).integers(0, 1 << bits, (h, w, n))
        noise = np.sort(noise, axis=1)
        chunk = lambda name, body: struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))
        lines = b""
        for x0, y0, dx, dy in ([(0, 0, 1, 1)] if not interlace else [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]):
            part = noise[y0::dy, x0::dx]
            if part.size:
                lines += b"".join(b"\0" + r for r in packed(part.reshape(part.shape[0], -1), bits))
        table = chunk(b"PLTE", bytes(rng.randrange(256) for _ in range(3 << min(bits, 8)))) if color == 3 else b""
        data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, bits, color, 0, 0, interlace)) + table + chunk(b"IDAT", zlib.compress(lines)) + chunk(b"IEND", b"")
        out(f"bits{bits}c{color}i{interlace}", "png", data)
print(len(list(dest.iterdir())), "files")
