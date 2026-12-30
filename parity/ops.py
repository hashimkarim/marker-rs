"""Random cases for the small operations the port re-implements, with the
answers of the Python packages.

  python parity/ops.py <group> | parity ops

A record is a u32 length, a JSON header {op, args, arrays: [[dtype, shape]]}
and the arrays' bytes; the last array (or args["out"]) is the answer.
"""
import json
import struct
import sys

import cv2
import numpy as np
from PIL import Image

GROUPS = {}
rng = np.random.default_rng(20261226)


def group(fn):
    GROUPS[fn.__name__] = fn
    return fn


def page(lo=3, hi=400):
    """A random image: noise, blurred noise, or text-like black strokes on white."""
    h, w = (int(v) for v in rng.integers(lo, hi, 2))
    kind = rng.integers(0, 3)
    a = rng.integers(0, 256, (h, w), np.uint8)
    if kind == 1:
        a = cv2.GaussianBlur(a, (5, 5), 0)
    elif kind == 2:
        a = np.where(cv2.GaussianBlur(a, (7, 7), 0) < 124, 20, 250).astype(np.uint8)
    return a


@group
def ink():
    from marker.utils.image import is_blank_gray

    for i in range(20000):
        a = page(1, 120 if i % 4 else 12)
        if i % 5 == 0:  # faint strokes
            a = (a // int(rng.integers(6, 20)) + int(rng.integers(0, 200))).astype(np.uint8)
        b = cv2.GaussianBlur(a, (7, 7), 0)
        b = cv2.adaptiveThreshold(b, 255, cv2.ADAPTIVE_THRESH_GAUSSIAN_C, cv2.THRESH_BINARY_INV, 31, 15)
        yield "ink", {"blank": is_blank_gray(a)}, a, b


@group
def pillow():
    for i in range(1500):
        a = page(1, 400)
        h, w = a.shape
        image = Image.fromarray(a)
        size = tuple(int(v) for v in rng.integers(1, 500, 2))
        for name in ("bilinear", "bicubic"):
            yield name, {}, a, np.asarray(image.resize(size, getattr(Image.Resampling, name.upper())))
        factors = tuple(int(v) for v in rng.integers(1, 9, 2))
        yield "reduce", {"factors": factors}, a, np.asarray(image.reduce(factors))
        side = int(rng.integers(8, 384))
        if i % 3 == 0:  # a long line, as formulas are
            image = image.resize((int(rng.integers(400, 6000)), int(rng.integers(5, 384))))
        small = image.copy()
        small.thumbnail((side, side))
        yield "thumbnail", {"side": side}, np.asarray(image), np.asarray(small)


@group
def image():
    for _ in range(400):
        a = page()
        h, w = a.shape
        s = rng.uniform(0.05, 1, 2) if rng.random() < 0.7 else np.repeat(rng.uniform(0.05, 1), 2)
        if rng.random() < 0.3:
            s = 1 / rng.integers(1, 6, 2)
            h, w = (h // int(1 / s[0])) * int(1 / s[0]), (w // int(1 / s[1])) * int(1 / s[1])
            if not h or not w:
                continue
            a = np.ascontiguousarray(a[:h, :w])
        size = max(1, round(w * s[1])), max(1, round(h * s[0]))
        yield "resize_area", {"size": size}, a, cv2.resize(a, size, interpolation=cv2.INTER_AREA)
        size = max(1, round(w * rng.uniform(0.2, 4))), max(1, round(h * rng.uniform(0.2, 4)))
        yield "resize_linear", {"size": size}, a, cv2.resize(a, size, interpolation=cv2.INTER_LINEAR)
        yield "resize_area", {"size": size}, a, cv2.resize(a, size, interpolation=cv2.INTER_AREA)
        f = 1.0 - a.astype(np.float32) / 255.0
        yield "widen", {"w": size[0]}, f, cv2.resize(f, (size[0], h), interpolation=cv2.INTER_LINEAR)
    for i in range(300):
        a = page(20, 500 if i < 180 else 2400)
        if i % 3 == 0:  # narrow: every length of the last pixels of a row
            a = page(400, 2000)[:, :rng.integers(6, 40)].copy()
        h, w = a.shape
        angle = float(rng.uniform(-45, 45)) if rng.random() < 0.7 else float(np.arange(-3, 3, 0.1)[rng.integers(60)])
        m = cv2.getRotationMatrix2D((w / 2, h / 2), angle, 1.0)
        yield "rotation_matrix", {"angle": angle, "center": [w / 2, h / 2]}, m
        yield "warp", {"angle": angle, "border": "zero"}, a, cv2.warpAffine(a, m, (w, h))
        yield "warp", {"angle": angle, "border": "replicate"}, a, cv2.warpAffine(
            a, m, (w, h), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
    for i in range(200):
        a = page(1, 300 if i < 180 else 1500)
        mask = (a > rng.integers(60, 200)).astype(np.uint8)
        for c in (4, 8):
            n, lab, stats, _ = cv2.connectedComponentsWithStats(mask, connectivity=c)
            yield "components", {"eight": c == 8}, mask, lab.astype(np.int32), stats[1:].astype(np.int32)
    for i in range(200):
        a = page(1 if i < 40 else 20, 500)
        kw, kh = (int(v) for v in rng.integers(1, 40 if i % 2 else 8, 2))
        kernel = np.ones((kh, kw), np.uint8)
        yield "dilate", {"size": [kw, kh]}, a, cv2.dilate(a, kernel)
        yield "open", {"size": [kw, kh]}, a, cv2.morphologyEx(a, cv2.MORPH_OPEN, kernel)
        yield "otsu", {}, a, np.array([cv2.threshold(a, 0, 255, cv2.THRESH_BINARY | cv2.THRESH_OTSU)[0]])
        f = float(rng.uniform(0.15, 0.99)) if i % 4 else 0.5
        if min(a.shape) * f >= 1:
            yield "shrink_area", {"f": f}, a, cv2.resize(a, None, fx=f, fy=f, interpolation=cv2.INTER_AREA)
    for _ in range(20):
        rgb = rng.integers(0, 256, (97, 61, 3), np.uint8)
        yield "rgb_to_l", {}, rgb, np.asarray(Image.fromarray(rgb).convert("L"))
        yield "rgb_to_gray", {}, rgb, cv2.cvtColor(rgb, cv2.COLOR_RGB2GRAY)


@group
def jpeg():
    yield from files("JPEG", 3000)


@group
def webp():
    yield from files("WEBP", 1000)


@group
def plain():
    yield from files("BMP", 300)
    yield from files("TIFF", 300)


@group
def encodings():
    """Every character in every encoding of a file (`OUTPUT_ENCODING`)."""
    import codecs

    every = "".join(map(chr, [*range(0xD800), *range(0xE000, 0x110000)]))
    raw = np.frombuffer(every.encode(), np.uint8)
    names = "utf-8 UTF8 utf-8-sig utf-16 utf-16-le utf_16_be utf-32 utf-32-le utf-32-be ascii latin-1 ISO-8859-1 koi8-r cp866"
    names = [*names.split(), *(f"cp{n}" for n in range(1250, 1259)), "windows-1252", "cp874"]
    names += [f"iso8859-{n}" for n in range(1, 17) if n != 12]
    for name in names:
        codecs.lookup(name)
        yield "encode", {"name": name}, raw, np.frombuffer(every.encode(name, errors="replace"), np.uint8)


def files(kind, count):
    """Files that Pillow writes: noise, gradients, drawings and flat colours."""
    import io

    for i in range(count):
        h, w = (int(v) for v in rng.integers(1, 40 if i % 3 else 300, 2))
        a = rng.integers(0, 256, (h, w, 3), np.uint8)
        if i % 4 == 1:
            a = cv2.GaussianBlur(a, (9, 9), 0)
        elif i % 4 == 2:
            a = np.where(cv2.GaussianBlur(a, (7, 7), 0) < 124, 0, 255).astype(np.uint8)
        elif i % 4 == 3:
            a = np.repeat(np.repeat(a[::8, ::8], 8, 0), 8, 1)[:h, :w]
        buffer = io.BytesIO()
        Image.fromarray(a).save(buffer, kind)
        yield kind.lower(), {}, a, np.frombuffer(buffer.getvalue(), np.uint8)


@group
def lanczos():
    for i in range(1500):
        h, w, h2, w2 = (int(v) for v in rng.integers(1, 40 if i % 3 else 300, 4))
        a = rng.integers(0, 256, (h, w, 3), np.uint8)
        if i % 2:
            a = np.where(cv2.GaussianBlur(a, (7, 7), 0) < 124, 0, 255).astype(np.uint8)
        yield "lanczos", {}, a, np.asarray(Image.fromarray(a).resize((w2, h2), Image.Resampling.LANCZOS))


@group
def numeric():
    for lo, hi in ((-100, 90), (-20, 0), (-1, 1), (-110, 100)):
        x = rng.uniform(lo, hi, 200_000).astype(np.float32)
        yield "exp_f32", {}, x, np.exp(x)
    x = np.exp(rng.uniform(-80, 80, 200_000)).astype(np.float32)
    yield "log_f32", {}, x, np.log(x)
    x = rng.uniform(0.5, 60, 200_000).astype(np.float32)
    yield "log_f32", {}, x, np.log(x)
    for _ in range(300):
        n = int(rng.integers(1, 400))
        x = rng.normal(0, 10, n).astype(np.float32)
        yield "sum_f32", {}, x, np.array([x.sum(), x.mean(), np.median(x), np.std(x)], np.float32)
        x = rng.normal(0, 10, n)
        q = float(rng.uniform(0, 100))
        yield "sum_f64", {"q": q}, x, np.array([x.sum(), x.mean(), np.median(x), np.std(x), np.percentile(x, q)])
        x = x.astype(np.float32)
        yield "logaddexp_f32", {}, x, np.logaddexp(0.0, -x)


def main():
    if sys.argv[1] == "--list":
        print(*GROUPS)
        return
    out, count = sys.stdout.buffer, 0
    for op, args, *arrays in GROUPS[sys.argv[1]]():
        arrays = [np.ascontiguousarray(a) for a in arrays]
        head = json.dumps({"op": op, "args": args, "arrays": [[a.dtype.str, a.shape] for a in arrays]}).encode()
        out.write(struct.pack("<I", len(head)) + head)
        for a in arrays:
            out.write(a.tobytes())
        count += 1
    out.flush()
    print(f"cases: {count}", file=sys.stderr)


if __name__ == "__main__":
    main()
