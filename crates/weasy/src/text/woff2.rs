//! WOFF 2 fonts: <https://www.w3.org/TR/WOFF2/>.

use super::woff::{assemble, number};

const TAGS: &[u8; 63 * 4] = b"cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLCgasphdmx\
    kernLTSHPCLTVDMXvheavmtxBASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacntavarbdatbloc\
    bslncvarfdscfeatfmtxfvargvarhstyjustlcarmortmorxopbdproptrakZapfSilfGlatGlocFeatSill";

/// Reads one kind of data after the other.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn i16(&mut self) -> Option<i16> {
        self.u16().map(|value| value as i16)
    }

    fn u32(&mut self) -> Option<usize> {
        self.take(4).and_then(|bytes| number(bytes, 0, 4))
    }

    /// `UIntBase128`
    fn long(&mut self) -> Option<usize> {
        let mut value = 0usize;
        for i in 0..5 {
            let byte = self.byte()?;
            if i == 0 && byte == 0x80 {
                return None;
            }
            value = value << 7 | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return u32::try_from(value).ok().map(|_| value);
            }
        }
        None
    }

    /// `255UInt16`
    fn short(&mut self) -> Option<usize> {
        Some(match self.byte()? {
            253 => usize::from(self.u16()?),
            254 => usize::from(self.byte()?) + 506,
            255 => usize::from(self.byte()?) + 253,
            value => usize::from(value),
        })
    }
}

struct Table<'a> {
    tag: [u8; 4],
    is_transformed: bool,
    data: &'a [u8],
}

pub fn decode(file: &[u8]) -> Option<Vec<u8>> {
    let flavor: [u8; 4] = file.get(4..8)?.try_into().ok()?;
    if &flavor == b"ttcf" {
        return None;
    }
    let count = number(file, 12, 2)?;
    let compressed_size = number(file, 20, 4)?;
    let mut reader = Reader(file.get(48..)?);
    let mut sizes = Vec::with_capacity(count);
    for _ in 0..count {
        let flags = reader.byte()?;
        let tag: [u8; 4] = match usize::from(flags & 0x3f) {
            63 => reader.take(4)?.try_into().ok()?,
            index => TAGS[index * 4..index * 4 + 4].try_into().ok()?,
        };
        let version = flags >> 6;
        let is_transformed = if matches!(&tag, b"glyf" | b"loca") { version == 0 } else { version != 0 };
        let size = reader.long()?;
        let size = if is_transformed { reader.long()? } else { size };
        sizes.push((tag, is_transformed, size));
    }
    let total = sizes.iter().map(|(.., size)| size).sum::<usize>();
    let data = decompress(reader.take(compressed_size)?, total)?;
    let mut data = Reader(&data);
    let mut tables = Vec::with_capacity(count);
    for (tag, is_transformed, size) in sizes {
        tables.push(Table { tag, is_transformed, data: data.take(size)? });
    }

    let find = |tag: &[u8; 4]| tables.iter().find(|table| table.tag == *tag);
    let glyphs = match find(b"glyf") {
        Some(table) if table.is_transformed => Some(Glyphs::read(table.data)?),
        _ => None,
    };
    let mut result = Vec::with_capacity(count);
    for table in &tables {
        let data = match (&table.tag, &glyphs) {
            (b"glyf", Some(glyphs)) => glyphs.data.clone(),
            (b"loca", Some(glyphs)) => glyphs.offsets.clone(),
            (b"head", Some(glyphs)) => {
                let mut head = table.data.to_vec();
                head.get_mut(50..52)?.copy_from_slice(&u16::from(glyphs.is_long).to_be_bytes());
                head
            }
            (b"hmtx", _) if table.is_transformed => {
                metrics(table.data, number(find(b"hhea")?.data, 34, 2)?, &glyphs.as_ref()?.left_edges)?
            }
            _ if table.is_transformed => return None,
            _ => table.data.to_vec(),
        };
        result.push((table.tag, data));
    }
    Some(assemble(flavor, result))
}

fn decompress(data: &[u8], size: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    cores::memory::check(size).ok()?;
    let mut result = Vec::new();
    let limit = size as u64 + 1;
    brotli_decompressor::Decompressor::new(data, 4096).take(limit).read_to_end(&mut result).ok()?;
    (result.len() == size).then_some(result)
}

/// Advance widths and left side bearings, of which some are the left edges of
/// the glyphs.
fn metrics(data: &[u8], full: usize, left_edges: &[i16]) -> Option<Vec<u8>> {
    let mut reader = Reader(data);
    let flags = reader.byte()?;
    let widths = reader.take(full * 2)?;
    let mut result = Vec::with_capacity(left_edges.len() * 4);
    for (i, edge) in left_edges.iter().enumerate() {
        let is_full = i < full;
        if is_full {
            result.extend(&widths[i * 2..i * 2 + 2]);
        }
        let is_omitted = flags & if is_full { 1 } else { 2 } != 0;
        let bearing = if is_omitted { *edge } else { reader.i16()? };
        result.extend(bearing.to_be_bytes());
    }
    Some(result)
}

struct Glyphs {
    data: Vec<u8>,
    offsets: Vec<u8>,
    is_long: bool,
    left_edges: Vec<i16>,
}

/// The parts of a transformed `glyf` table.
struct Streams<'a> {
    contours: Reader<'a>,
    points: Reader<'a>,
    flags: Reader<'a>,
    glyphs: Reader<'a>,
    composites: Reader<'a>,
    boxes: Reader<'a>,
    instructions: Reader<'a>,
}

impl Glyphs {
    fn read(data: &[u8]) -> Option<Glyphs> {
        let mut reader = Reader(data);
        reader.u16()?;
        let options = reader.u16()?;
        let count = usize::from(reader.u16()?);
        let is_long = reader.u16()? != 0;
        let mut sizes = [0; 7];
        for size in &mut sizes {
            *size = reader.u32()?;
        }
        let mut streams = Vec::with_capacity(7);
        for size in sizes {
            streams.push(Reader(reader.take(size)?));
        }
        let [contours, points, flags, glyphs, composites, mut boxes, instructions] = streams.try_into().ok()?;
        let has_box = boxes.take(count.div_ceil(32) * 4)?;
        let overlaps = if options & 1 != 0 { reader.take(count.div_ceil(8))? } else { &[] };
        let bit = |bits: &[u8], i: usize| bits.get(i / 8).is_some_and(|byte| byte & 0x80 >> (i % 8) != 0);

        let mut streams = Streams { contours, points, flags, glyphs, composites, boxes, instructions };
        let mut data = Vec::new();
        let mut starts = vec![0];
        let mut left_edges = Vec::with_capacity(count);
        for i in 0..count {
            let edge = streams.glyph(bit(has_box, i), bit(overlaps, i), &mut data)?;
            left_edges.push(edge);
            data.resize(data.len().next_multiple_of(4), 0);
            starts.push(data.len());
        }
        let is_long = is_long || data.len() >= 0x20000;
        let offsets = if is_long {
            starts.iter().flat_map(|start| (*start as u32).to_be_bytes()).collect()
        } else {
            starts.iter().flat_map(|start| ((*start / 2) as u16).to_be_bytes()).collect()
        };
        Some(Glyphs { data, offsets, is_long, left_edges })
    }
}

impl Streams<'_> {
    /// Writes a glyph and returns its left edge.
    fn glyph(&mut self, has_box: bool, overlaps: bool, out: &mut Vec<u8>) -> Option<i16> {
        let contours = self.contours.i16()?;
        if contours == 0 {
            return (!has_box).then_some(0);
        }
        out.extend(contours.to_be_bytes());
        if contours < 0 {
            if !has_box {
                return None;
            }
            let bounds = self.boxes.take(8)?;
            out.extend(bounds);
            self.parts(out)?;
            return Some(i16::from_be_bytes([bounds[0], bounds[1]]));
        }

        let mut ends = Vec::with_capacity(contours as usize);
        let mut count = 0;
        for _ in 0..contours {
            count += self.points.short()?;
            ends.push(u16::try_from(count.checked_sub(1)?).ok()?);
        }
        let mut steps = Vec::with_capacity(count);
        let (mut x, mut y) = (0i32, 0i32);
        let mut bounds: Option<[i32; 4]> = None;
        for _ in 0..count {
            let (is_on, dx, dy) = self.step()?;
            (x, y) = (x + dx, y + dy);
            let [left, bottom, right, top] = bounds.unwrap_or([x, y, x, y]);
            bounds = Some([left.min(x), bottom.min(y), right.max(x), top.max(y)]);
            steps.push((is_on, dx, dy));
        }
        let left = if has_box {
            let bounds = self.boxes.take(8)?;
            out.extend(bounds);
            i16::from_be_bytes([bounds[0], bounds[1]])
        } else {
            let bounds = bounds.unwrap_or_default().map(|edge| edge as i16);
            out.extend(bounds.iter().flat_map(|edge| edge.to_be_bytes()));
            bounds[0]
        };
        out.extend(ends.iter().flat_map(|end| end.to_be_bytes()));
        self.instructions(out)?;
        write_points(&steps, overlaps, out);
        Some(left)
    }

    fn instructions(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let size = self.glyphs.short()?;
        out.extend((size as u16).to_be_bytes());
        out.extend(self.instructions.take(size)?);
        Some(())
    }

    /// Copies the parts of a composite glyph.
    fn parts(&mut self, out: &mut Vec<u8>) -> Option<()> {
        const WORDS: u16 = 1;
        const SCALE: u16 = 8;
        const MORE: u16 = 0x20;
        const TWO_SCALES: u16 = 0x40;
        const MATRIX: u16 = 0x80;
        const INSTRUCTIONS: u16 = 0x100;
        let mut has_instructions = false;
        loop {
            let flags = self.composites.u16()?;
            has_instructions |= flags & INSTRUCTIONS != 0;
            let scale = match flags {
                _ if flags & SCALE != 0 => 2,
                _ if flags & TWO_SCALES != 0 => 4,
                _ if flags & MATRIX != 0 => 8,
                _ => 0,
            };
            out.extend(flags.to_be_bytes());
            out.extend(self.composites.take(2 + if flags & WORDS != 0 { 4 } else { 2 } + scale)?);
            if flags & MORE == 0 {
                break;
            }
        }
        if has_instructions { self.instructions(out) } else { Some(()) }
    }

    /// Whether the next point is on the curve, and its distance from the last.
    fn step(&mut self) -> Option<(bool, i32, i32)> {
        let flag = self.flags.byte()?;
        let is_on = flag & 0x80 == 0;
        let flag = i32::from(flag & 0x7f);
        let mut next = || self.glyphs.byte().map(i32::from);
        let x = |size: i32| if flag & 1 != 0 { size } else { -size };
        let y = |size: i32| if flag & 2 != 0 { size } else { -size };
        let (dx, dy) = match flag {
            0..10 => (0, x(((flag & 14) << 7) + next()?)),
            10..20 => (x((((flag - 10) & 14) << 7) + next()?), 0),
            20..84 => {
                let (high, low) = (flag - 20, next()?);
                (x(1 + (high & 0x30) + (low >> 4)), y(1 + ((high & 0x0c) << 2) + (low & 0x0f)))
            }
            84..120 => {
                let high = flag - 84;
                (x(1 + ((high / 12) << 8) + next()?), y(1 + (((high % 12) >> 2) << 8) + next()?))
            }
            120..124 => {
                let (a, b, c) = (next()?, next()?, next()?);
                (x((a << 4) + (b >> 4)), y(((b & 0x0f) << 8) + c))
            }
            _ => (x((next()? << 8) + next()?), y((next()? << 8) + next()?)),
        };
        Some((is_on, dx, dy))
    }
}

/// Writes the flags and coordinates of a simple glyph.
fn write_points(steps: &[(bool, i32, i32)], overlaps: bool, out: &mut Vec<u8>) {
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    let mut flags: Vec<(u8, u8)> = Vec::new();
    // The bits for a short distance, and for the same place or a positive one.
    let coordinate = |distance: i32, short: u8, same: u8, out: &mut Vec<u8>| -> u8 {
        if distance == 0 {
            same
        } else if distance.abs() < 256 {
            out.push(distance.unsigned_abs() as u8);
            if distance > 0 { short | same } else { short }
        } else {
            out.extend((distance as i16).to_be_bytes());
            0
        }
    };
    for (i, (is_on, dx, dy)) in steps.iter().enumerate() {
        let mut flag = u8::from(*is_on);
        flag |= coordinate(*dx, 2, 16, &mut xs) | coordinate(*dy, 4, 32, &mut ys);
        if overlaps && i == 0 {
            flag |= 0x40;
        }
        match flags.last_mut() {
            Some((last, repeats)) if *last == flag && *repeats < 255 => *repeats += 1,
            _ => flags.push((flag, 0)),
        }
    }
    for (flag, repeats) in flags {
        if repeats == 0 {
            out.push(flag);
        } else {
            out.extend([flag | 8, repeats]);
        }
    }
    out.extend(xs);
    out.extend(ys);
}
