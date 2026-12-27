use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr;

use imgops::Image;
use openjpeg_sys as sys;

use crate::bytes::Reader;
use crate::{Error, Picture, Pixels, Result, broken};

/// The modes Pillow reads from the header.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Gray,
    Gray16,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
}

fn mode(parts: u16, bits: u8) -> Result<Mode> {
    Ok(match parts {
        1 if bits > 8 => Mode::Gray16,
        1 => Mode::Gray,
        2 => Mode::GrayAlpha,
        3 => Mode::Rgb,
        4 => Mode::Rgba,
        _ => return Err(Error::Unknown),
    })
}

struct Header {
    size: (usize, usize),
    mode: Mode,
    table: Option<Vec<[u8; 3]>>,
}

fn codestream(data: &[u8]) -> Result<Header> {
    let mut reader = Reader::big(data);
    reader.at = 8;
    let (w, h, left, top) = (reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?);
    reader.take(16)?;
    let parts = reader.u16()?;
    let bits = (reader.u8()? & 0x7f) + 1;
    let size = (w.saturating_sub(left) as usize, h.saturating_sub(top) as usize);
    Ok(Header { size, mode: mode(parts, bits)?, table: None })
}

/// The next box: its name and what is in it.
fn next_box<'a>(reader: &mut Reader<'a>) -> Result<(&'a [u8], &'a [u8])> {
    let len = reader.u32()?;
    let name = reader.take(4)?;
    let len = match len {
        0 => reader.data.len() - reader.at,
        1 => (reader.u64()? as usize).checked_sub(16).ok_or(Error::Unknown)?,
        n => (n as usize).checked_sub(8).ok_or(Error::Unknown)?,
    };
    Ok((name, reader.take(len)?))
}

fn boxes(data: &[u8]) -> Result<Header> {
    let mut reader = Reader::big(data);
    let header = loop {
        let (name, body) = next_box(&mut reader)?;
        if name == b"jp2h" {
            break body;
        }
    };
    let mut reader = Reader::big(header);
    let mut size = None;
    let mut found = None;
    let mut parts = 0;
    let (mut table, mut is_plain, mut is_cmyk) = (None, false, false);
    while reader.at < header.len() {
        let (name, body) = next_box(&mut reader)?;
        let mut body = Reader::big(body);
        match name {
            b"ihdr" => {
                let (h, w) = (body.u32()? as usize, body.u32()? as usize);
                parts = body.u16()?;
                size = Some((w, h));
                found = mode(parts, body.u8()? & 0x7f).ok();
            }
            b"colr" => {
                let method = body.u8()?;
                body.take(2)?;
                let space = body.u32()?;
                if method == 1 {
                    is_plain = [0, 15, 17].contains(&space);
                    is_cmyk = space == 12;
                    if is_cmyk && parts == 4 {
                        found = Some(Mode::Cmyk);
                    }
                }
            }
            b"pclr" if matches!(found, Some(Mode::Gray | Mode::GrayAlpha)) && !is_plain => {
                let (count, columns) = (body.u16()?, usize::from(body.u8()?));
                let bits = body.take(columns)?.iter().max().copied().unwrap_or(0);
                if bits <= 8 {
                    if columns < 3 || is_cmyk || found == Some(Mode::GrayAlpha) {
                        return broken("JPEG 2000 files with this kind of colour table are not supported");
                    }
                    let mut colors = Vec::new();
                    for _ in 0..count {
                        let color = body.take(columns)?;
                        colors.push([color[0], color[1], color[2]]);
                    }
                    table = Some(colors);
                }
            }
            _ => {}
        }
    }
    match (size, found) {
        (Some(size), Some(mode)) => Ok(Header { size, mode, table }),
        _ => Err(Error::Unknown),
    }
}

unsafe extern "C" fn read(buffer: *mut c_void, len: usize, source: *mut c_void) -> usize {
    // SAFETY: `source` is the reader given to the stream, `buffer` has room
    // for `len` bytes.
    unsafe {
        let source = &mut *source.cast::<Reader>();
        let rest = &source.data[source.at.min(source.data.len())..];
        if rest.is_empty() {
            return usize::MAX;
        }
        let len = len.min(rest.len());
        ptr::copy_nonoverlapping(rest.as_ptr(), buffer.cast(), len);
        source.at += len;
        len
    }
}

unsafe extern "C" fn skip(len: i64, source: *mut c_void) -> i64 {
    // SAFETY: as for `read`.
    let source = unsafe { &mut *source.cast::<Reader>() };
    source.at = source.at.saturating_add_signed(len as isize).min(source.data.len());
    len
}

unsafe extern "C" fn seek(at: i64, source: *mut c_void) -> i32 {
    // SAFETY: as for `read`.
    let source = unsafe { &mut *source.cast::<Reader>() };
    source.at = at as usize;
    i32::from(source.at <= source.data.len())
}

/// A decoded component.
struct Part<T> {
    w: usize,
    h: usize,
    dx: usize,
    dy: usize,
    data: Vec<T>,
}

struct Decoded<T> {
    parts: Vec<Part<T>>,
    is_ycc: bool,
}

/// `sample` brings a sample with so many bits to what is wanted.
fn decode<T: Copy + Default>(
    data: &[u8],
    is_boxed: bool,
    has_table: bool,
    sample: impl Fn(i32, u32) -> T,
) -> Option<Decoded<T>> {
    let mut source = Reader::big(data);
    // SAFETY: every pointer comes from the library and is checked, and freed
    // once below; `source` outlives the stream. Component data has `w * h`
    // samples after a successful decode.
    unsafe {
        let codec = sys::opj_create_decompress(if is_boxed {
            sys::CODEC_FORMAT::OPJ_CODEC_JP2
        } else {
            sys::CODEC_FORMAT::OPJ_CODEC_J2K
        });
        let stream = sys::opj_stream_create(1 << 20, 1);
        let mut image: *mut sys::opj_image_t = ptr::null_mut();
        let mut out = None;
        if !codec.is_null() && !stream.is_null() {
            sys::opj_stream_set_read_function(stream, Some(read));
            sys::opj_stream_set_skip_function(stream, Some(skip));
            sys::opj_stream_set_seek_function(stream, Some(seek));
            sys::opj_stream_set_user_data(stream, (&raw mut source).cast(), None);
            sys::opj_stream_set_user_data_length(stream, data.len() as u64);
            let mut options = MaybeUninit::<sys::opj_dparameters_t>::zeroed();
            sys::opj_set_default_decoder_parameters(options.as_mut_ptr());
            let mut options = options.assume_init();
            // Pillow applies the colour table itself.
            if has_table {
                options.flags |= sys::OPJ_DPARAMETERS_IGNORE_PCLR_CMAP_CDEF_FLAG;
            }
            if sys::opj_setup_decoder(codec, &mut options) != 0
                && sys::opj_read_header(stream, codec, &mut image) != 0
                && sys::opj_decode(codec, stream, image) != 0
            {
                let parts = std::slice::from_raw_parts_mut((*image).comps, (*image).numcomps as usize);
                let part = |c: &mut sys::opj_image_comp_t| {
                    let (w, h) = (c.w as usize, c.h as usize);
                    let offset = if c.sgnd != 0 { 1 << (c.prec - 1) } else { 0 };
                    let data = if c.data.is_null() {
                        vec![T::default(); w * h]
                    } else {
                        let data = std::slice::from_raw_parts(c.data, w * h);
                        let data = data.iter().map(|v| sample(v + offset, c.prec)).collect();
                        // It is four times as large.
                        sys::opj_image_data_free(c.data.cast());
                        c.data = ptr::null_mut();
                        data
                    };
                    Part { w, h, dx: c.dx as usize, dy: c.dy as usize, data }
                };
                out = Some(Decoded {
                    parts: parts.iter_mut().map(part).collect(),
                    is_ycc: (*image).color_space == sys::COLOR_SPACE::OPJ_CLRSPC_SYCC,
                });
            }
        }
        if !image.is_null() {
            sys::opj_image_destroy(image);
        }
        if !stream.is_null() {
            sys::opj_stream_destroy(stream);
        }
        if !codec.is_null() {
            sys::opj_destroy_codec(codec);
        }
        out
    }
}

pub fn open(data: &[u8]) -> Result<Picture> {
    let is_boxed = data.starts_with(b"\0\0\0\x0c");
    let header = if is_boxed { boxes(data)? } else { codestream(data)? };
    let (w, h) = header.size;
    if w == 0 || h == 0 {
        return Err(Error::Unknown);
    }
    // OpenJPEG has 32 bits for each sample.
    let wanted = match header.mode {
        Mode::Gray | Mode::Gray16 => 1,
        Mode::GrayAlpha => 2,
        Mode::Rgb => 3,
        Mode::Rgba | Mode::Cmyk => 4,
    };
    crate::check_need(w, h, 4 * wanted)?;
    let scaled = |v: i32, from: u32, to: u32| if from > to { v >> (from - to) } else { v << (to - from) };
    let has_table = header.table.is_some();
    if header.mode == Mode::Gray16 {
        let decoded = decode(data, is_boxed, has_table, |v, bits| scaled(v, bits, 16) as u16);
        return match decoded.map(|mut d| d.parts.swap_remove(0)) {
            Some(part) if part.w == w && part.h == h => {
                Ok(Picture { pixels: Pixels::Gray16(Image::from_vec(w, h, part.data)), frames: 1 })
            }
            _ => broken("broken data stream when reading image file"),
        };
    }
    // Numbers of colours are not scaled.
    let sample = |v, bits| if has_table { v as u8 } else { scaled(v, bits, 8) as u8 };
    let Some(mut decoded) = decode(data, is_boxed, has_table, sample) else {
        return broken("broken data stream when reading image file");
    };
    let is_ycc = decoded.is_ycc;
    let parts = &decoded.parts;
    if parts.is_empty() || parts[0].w != w || parts[0].h != h {
        return broken("broken data stream when reading image file");
    }
    // Components may be stored smaller than the picture.
    fn image<const N: usize>(w: usize, h: usize, f: impl Fn(usize) -> [u8; N]) -> Image<[u8; N]> {
        Image::from_vec(w, h, (0..w * h).map(f).collect())
    }
    let all = |i: usize, part: usize| {
        let p = &parts[part];
        let (x, y) = ((i % w / p.dx.max(1)).min(p.w - 1), (i / w / p.dy.max(1)).min(p.h - 1));
        p.data[y * p.w + x]
    };
    if parts.len() < wanted {
        return broken("broken data stream when reading image file");
    }
    let rgb = |[y, cb, cr]: [u8; 3]| if is_ycc { crate::ycbcr_to_rgb([y, cb, cr]) } else { [y, cb, cr] };
    let pixels = match header.mode {
        Mode::Gray => {
            let one = Image::from_vec(w, h, decoded.parts.swap_remove(0).data);
            match header.table {
                Some(table) => Pixels::Indexed(one, table),
                None => Pixels::Gray(one),
            }
        }
        Mode::Gray16 => unreachable!("returned above"),
        Mode::GrayAlpha => Pixels::GrayAlpha(image(w, h, |i| [all(i, 0), all(i, 1)])),
        Mode::Rgb => Pixels::Rgb(image(w, h, |i| rgb([all(i, 0), all(i, 1), all(i, 2)]))),
        Mode::Rgba => Pixels::Rgba(image(w, h, |i| {
            let [r, g, b] = rgb([all(i, 0), all(i, 1), all(i, 2)]);
            [r, g, b, all(i, 3)]
        })),
        Mode::Cmyk => Pixels::Cmyk(image(w, h, |i| [all(i, 0), all(i, 1), all(i, 2), all(i, 3)])),
    };
    Ok(Picture { pixels, frames: 1 })
}
