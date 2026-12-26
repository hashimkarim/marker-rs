//! Fonts whose glyphs are small black and white pictures.

use std::collections::BTreeMap;

use super::object::{Dict, Object, Pdf, indirect, stream};
use super::sfnt::{Tables, u16_at, u32_at};

struct Glyph {
    width: usize,
    height: usize,
    x: i64,
    y: i64,
    advance: usize,
    picture: Picture,
}

enum Picture {
    Bits(Vec<u8>),
    /// Other glyphs with their positions.
    Parts(Vec<(usize, i64, i64)>),
}

fn signed(byte: u8) -> i64 {
    i64::from(byte as i8)
}

fn is_set(bits: &[u8], at: usize) -> bool {
    bits.get(at / 8).is_some_and(|byte| byte >> (7 - at % 8) & 1 == 1)
}

/// The sizes in a table: height, width, both bearings and the advance.
type Metrics = [u8; 5];

fn glyph(format: usize, data: &[u8], metrics: Option<Metrics>) -> Option<Glyph> {
    let (metrics, data) = if format == 5 {
        (metrics?, data)
    } else {
        let start = if matches!(format, 1 | 2 | 8) { 5 } else { 8 };
        (data.get(..5)?.try_into().ok()?, data.get(start..).unwrap_or_default())
    };
    let [height, width, x, y, advance] = metrics;
    let (width, height) = (usize::from(width), usize::from(height));
    let stride = width.div_ceil(8);
    let picture = match format {
        _ if width == 0 || height == 0 || data.is_empty() => Picture::Bits(Vec::new()),
        1 | 6 => Picture::Bits(data.to_vec()),
        2 | 5 | 7 => {
            let mut bits = vec![0; height * stride];
            for at in (0..width * height).filter(|at| is_set(data, *at)) {
                bits[at / width * stride + at % width / 8] |= 0x80 >> (at % width % 8);
            }
            Picture::Bits(bits)
        }
        8 | 9 => {
            let start = if format == 9 { 0 } else { 1 };
            let part = |i: usize| {
                let at = start + 2 + 4 * i;
                Some((u16_at(data, at)?, signed(*data.get(at + 2)?), signed(*data.get(at + 3)?)))
            };
            Picture::Parts((0..u16_at(data, start)?).filter_map(part).collect())
        }
        _ => Picture::Bits(vec![0; height * stride]),
    };
    let advance = if format == 5 { width } else { advance.into() };
    Some(Glyph { width, height, x: signed(x), y: signed(y) - height as i64, advance, picture })
}

/// The glyphs of the first size in the font.
fn read(font: &[u8]) -> Option<BTreeMap<usize, Glyph>> {
    let tables = Tables::read(font)?;
    let (places, data) = (tables.get(b"EBLC")?, tables.get(b"EBDT")?);
    let array = u32_at(places, 8)?;
    let mut glyphs = BTreeMap::new();
    for i in 0..u32_at(places, 16)? {
        let entry = array + 8 * i;
        let (first, last) = (u16_at(places, entry)?, u16_at(places, entry + 2)?);
        let table = array + u32_at(places, entry + 4)?;
        let (format, picture_format) = (u16_at(places, table)?, u16_at(places, table + 2)?);
        let (start, body) = (u32_at(places, table + 4)?, table + 8);
        let metrics = || places.get(body + 4..body + 9)?.try_into().ok();
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        match format {
            1 | 3 => {
                let offset = |i| if format == 1 { u32_at(places, body + 4 * i) } else { u16_at(places, body + 2 * i) };
                for i in 0..=last.checked_sub(first)? {
                    found.push((first + i, offset(i)?, offset(i + 1)?));
                }
            }
            2 => {
                let size = u32_at(places, body)?;
                found.extend((first..=last).enumerate().map(|(i, id)| (id, i * size, (i + 1) * size)));
            }
            4 => {
                for i in 0..u32_at(places, body)? {
                    let at = body + 4 + 4 * i;
                    found.push((u16_at(places, at)?, u16_at(places, at + 2)?, u16_at(places, at + 6)?));
                }
            }
            5 => {
                let size = u32_at(places, body)?;
                for i in 0..u32_at(places, body + 12)? {
                    found.push((u16_at(places, body + 16 + 2 * i)?, i * size, (i + 1) * size));
                }
            }
            _ => {}
        }
        for (id, from, to) in found.into_iter().filter(|(_, from, to)| from < to) {
            let metrics = if matches!(format, 2 | 5) { metrics() } else { None };
            if let Some(new) = data.get(start + from..start + to).and_then(|data| glyph(picture_format, data, metrics))
            {
                glyphs.insert(id, new);
            }
        }
    }
    Some(glyphs)
}

fn bits(glyph: &Glyph, glyphs: &BTreeMap<usize, Glyph>) -> Vec<u8> {
    let parts = match &glyph.picture {
        Picture::Bits(bits) => return bits.clone(),
        Picture::Parts(parts) => parts,
    };
    let stride = glyph.width.div_ceil(8);
    let mut out = vec![0; glyph.height * stride];
    for (id, left, top) in parts {
        let Some(Glyph { width, height, picture: Picture::Bits(bits), .. }) = glyphs.get(id) else { continue };
        let part_width = 8 * width.div_ceil(8);
        for at in (0..part_width * height).filter(|at| is_set(bits, *at)) {
            let (x, y) = ((at % part_width) as i64 + left, (at / part_width) as i64 + top);
            if (0..8 * stride as i64).contains(&x) && (0..glyph.height as i64).contains(&y) {
                out[y as usize * stride + x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

pub fn describe(dict: &mut Dict, pdf: &mut Pdf, font: &[u8], used: &[u32], widths: &BTreeMap<u32, i64>) {
    let glyphs = read(font).unwrap_or_default();
    let (Some(first), Some(last)) = (used.first(), used.last()) else { return };
    let mut names: Vec<Object> = Vec::new();
    for glyph in widths.keys() {
        if glyph.checked_sub(1).is_none_or(|before| !widths.contains_key(&before)) {
            names.push(f64::from(*glyph).into());
        }
        names.push(format!("/{glyph}").into());
    }
    dict.set("FontBBox", [0usize, 0, 1, 1]);
    dict.set("FontMatrix", [1usize, 0, 0, 1, 0, 0]);
    dict.set("FirstChar", f64::from(*first));
    dict.set("LastChar", f64::from(*last));
    dict.set("Encoding", Dict::new([("Type", "/Encoding".into()), ("Differences", names.into())]));
    let mut advances = vec![0usize; (last - first + 1) as usize];
    let mut drawings = Dict::default();
    for (id, glyph) in glyphs.iter().filter(|(id, _)| used.contains(&(**id as u32))) {
        advances[id - *first as usize] = glyph.advance;
        let Glyph { width, height, x, y, .. } = glyph;
        let mut data = format!(
            "0 0 d0\n{width} 0 0 {height} {x} {y} cm\nBI\n/IM true\n/W\n{width}\n/H\n{height}\n/BPC 1\n/D [1 0]\nID\n"
        )
        .into_bytes();
        data.extend(bits(glyph, &glyphs));
        data.extend(b"\nEI");
        let drawing = stream(Dict::default(), data);
        pdf.add(&drawing);
        drawings.set(&id.to_string(), &drawing);
    }
    let drawings = indirect(drawings);
    pdf.add(&drawings);
    dict.set("Widths", advances);
    dict.set("CharProcs", &drawings);
}
