//! The tables of font files.

/// The tables of one font.
pub struct Tables<'a> {
    version: [u8; 4],
    tables: Vec<([u8; 4], std::borrow::Cow<'a, [u8]>)>,
}

/// Something that varies in a variable font.
pub struct Axis {
    pub tag: [u8; 4],
    pub min: f64,
    pub max: f64,
}

fn tag_at(data: &[u8], at: usize) -> Option<[u8; 4]> {
    data.get(at..at + 4)?.try_into().ok()
}

pub fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?).into())
}

pub fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    tag_at(data, at).map(|bytes| u32::from_be_bytes(bytes) as usize)
}

impl<'a> Tables<'a> {
    /// The first font of a file.
    pub fn read(data: &'a [u8]) -> Option<Tables<'a>> {
        let start = if data.starts_with(b"ttcf") { u32_at(data, 12)? } else { 0 };
        let version = tag_at(data, start)?;
        let mut tables = Vec::new();
        for i in 0..u16_at(data, start + 4)? {
            let entry = start + 12 + 16 * i;
            let (offset, length) = (u32_at(data, entry + 8)?, u32_at(data, entry + 12)?);
            tables.push((tag_at(data, entry)?, data.get(offset..offset.checked_add(length)?)?.into()));
        }
        Some(Tables { version, tables })
    }

    pub fn get(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        self.tables.iter().find(|(name, _)| name == tag).map(|(_, data)| &**data)
    }

    fn set(&mut self, tag: &[u8; 4], data: Vec<u8>) {
        self.tables.retain(|(name, _)| name != tag);
        self.tables.push((*tag, data.into()));
    }

    /// The axes of a variable font.
    pub fn axes(&self) -> Vec<Axis> {
        let read = || {
            let data = self.get(b"fvar")?;
            let (start, count, size) = (u16_at(data, 4)?, u16_at(data, 8)?, u16_at(data, 10)?);
            let fixed = |at: usize| Some(f64::from(u32_at(data, at)? as u32 as i32) / 65536.0);
            let axis = |i: usize| {
                let at = start + i * size;
                Some(Axis { tag: tag_at(data, at)?, min: fixed(at + 4)?, max: fixed(at + 12)? })
            };
            (0..count).map(axis).collect::<Option<Vec<Axis>>>()
        };
        read().unwrap_or_default()
    }

    /// The same font with nothing in its glyphs.
    pub fn without_glyphs(mut self) -> Tables<'a> {
        self.tables.retain(|(name, _)| ![b"CBDT", b"CBLC", b"SVG "].contains(&name));
        let count = self.get(b"maxp").and_then(|data| u16_at(data, 4)).unwrap_or(0);
        self.set(b"glyf", vec![0]);
        self.set(b"loca", vec![0; 2 * (count + 1)]);
        if let Some(mut head) = self.get(b"head").map(<[u8]>::to_vec).filter(|head| head.len() >= 52) {
            head[50..52].fill(0);
            self.set(b"head", head);
        }
        self
    }

    pub fn write(mut self) -> Vec<u8> {
        self.tables.sort_by_key(|(name, _)| *name);
        let count = self.tables.len();
        let power = count.max(1).ilog2();
        let mut out = self.version.to_vec();
        let search = 16usize << power;
        for number in [count, search, power as usize, 16 * count - search] {
            out.extend((number as u16).to_be_bytes());
        }
        let mut at = 12 + 16 * count;
        for (name, data) in &self.tables {
            out.extend(name);
            for number in [checksum(data), at as u32, data.len() as u32] {
                out.extend(number.to_be_bytes());
            }
            at += data.len().next_multiple_of(4);
        }
        for (_, data) in &self.tables {
            out.extend(&**data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0, |sum: u32, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}
