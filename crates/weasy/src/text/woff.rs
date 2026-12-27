//! Fonts that are compressed for the web.

use super::fonts::inflate;

pub(super) fn number(data: &[u8], at: usize, size: usize) -> Option<usize> {
    Some(data.get(at..at + size)?.iter().fold(0, |sum, byte| sum << 8 | usize::from(*byte)))
}

/// The font as an OpenType file. Other files are kept as they are.
pub fn decode(data: Vec<u8>) -> Option<Vec<u8>> {
    match data.get(..4) {
        Some(b"wOFF") => decode_1(&data),
        Some(b"wOF2") => super::woff2::decode(&data),
        _ => Some(data),
    }
}

fn decode_1(data: &[u8]) -> Option<Vec<u8>> {
    let mut tables = Vec::new();
    let mut total = 0;
    for i in 0..number(data, 12, 2)? {
        let at = 44 + 20 * i;
        let tag = data.get(at..at + 4)?;
        let [start, compressed, size, _] = [4, 8, 12, 16].map(|offset| number(data, at + offset, 4));
        let (start, compressed, size) = (start?, compressed?, size?);
        let table = data.get(start..start.checked_add(compressed)?)?;
        total += size;
        cores::memory::check(total).ok()?;
        let table = if compressed < size { inflate(table, size)? } else { table.to_vec() };
        if table.len() != size {
            return None;
        }
        tables.push((<[u8; 4]>::try_from(tag).ok()?, table));
    }
    Some(assemble(data.get(4..8)?.try_into().ok()?, tables))
}

fn checksum(table: &[u8]) -> u32 {
    table.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// An OpenType file with these tables.
pub(super) fn assemble(flavor: [u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| *tag);
    let count = tables.len() as u16;
    let power = 15 - count.max(1).leading_zeros() as u16;
    let range = 16u16 << power;
    let mut font = flavor.to_vec();
    for value in [count, range, power, (count * 16).wrapping_sub(range)] {
        font.extend(value.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, table) in &mut tables {
        if tag == b"head" && table.len() >= 12 {
            table[8..12].fill(0);
        }
        font.extend(*tag);
        for value in [checksum(table), offset as u32, table.len() as u32] {
            font.extend(value.to_be_bytes());
        }
        offset += table.len().next_multiple_of(4);
    }
    let mut head = None;
    for (tag, table) in &tables {
        if tag == b"head" {
            head = Some(font.len());
        }
        font.extend(table);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(checksum(&font));
    if let Some(head) = head.filter(|h| font.len() >= h + 12) {
        font[head + 8..head + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    font
}
