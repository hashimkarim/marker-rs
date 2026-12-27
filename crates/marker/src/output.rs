//! Writes converted documents to files, in the encoding and the image format
//! that `OUTPUT_ENCODING` and `OUTPUT_IMAGE_FORMAT` name.

use std::path::Path;

use encoding_rs::Encoding;
use imgops::Rgb;

use crate::renderers::Rendered;
use crate::{Result, pyjson};

/// The format of extracted pictures, as it is written in the setting.
pub fn image_format() -> String {
    pyext::env::var("OUTPUT_IMAGE_FORMAT").unwrap_or_else(|| "JPEG".into())
}

/// `Image.save` in the format of the setting.
pub fn encode_image(image: &Rgb) -> Result<Vec<u8>> {
    let format = image_format().to_uppercase();
    if image.w == 0 || image.h == 0 {
        return Err("cannot write empty image".into());
    }
    Ok(match &*format {
        "JPEG" => imgops::encode_jpeg(image),
        "PNG" => surya::encode_png(image),
        "WEBP" => imgops::encode_webp(image).ok_or("the image is too large for WebP")?,
        "BMP" => imgops::encode_bmp(image),
        "TIFF" => imgops::encode_tiff(image),
        _ => return Err(format!("unknown image format: {format}").into()),
    })
}

/// How Python writes one character.
enum Charset {
    Unicode,
    /// The first characters of Unicode, up to this one.
    First(u32),
    /// A code page of Windows or DOS.
    Page(&'static Encoding),
    /// An ISO 8859 set, which has the control characters U+0080 to U+009F.
    Iso(&'static Encoding),
}

/// `text.encode(name, errors="replace")`, as a file has it.
pub fn encode_text(text: &str, name: &str) -> Result<Vec<u8>> {
    let key = name.to_lowercase().replace([' ', '-'], "_");
    let wide = |mark: bool, bytes: &dyn Fn(char) -> Vec<u8>| {
        let mark = mark.then_some('\u{feff}');
        Ok(mark.into_iter().chain(text.chars()).flat_map(bytes).collect())
    };
    let utf16 = |c: char| -> Vec<u16> { c.encode_utf16(&mut [0; 2]).to_vec() };
    let charset = match &*key {
        "utf_8" | "utf8" | "u8" | "utf" | "cp65001" => Charset::Unicode,
        "utf_8_sig" => return wide(true, &|c| c.to_string().into_bytes()),
        "utf_16" | "utf16" | "u16" => return wide(true, &|c| utf16(c).iter().flat_map(|u| u.to_le_bytes()).collect()),
        "utf_16_le" | "utf_16le" | "unicodelittleunmarked" => {
            return wide(false, &|c| utf16(c).iter().flat_map(|u| u.to_le_bytes()).collect());
        }
        "utf_16_be" | "utf_16be" | "unicodebigunmarked" => {
            return wide(false, &|c| utf16(c).iter().flat_map(|u| u.to_be_bytes()).collect());
        }
        "utf_32" | "utf32" | "u32" => return wide(true, &|c| (c as u32).to_le_bytes().to_vec()),
        "utf_32_le" | "utf_32le" => return wide(false, &|c| (c as u32).to_le_bytes().to_vec()),
        "utf_32_be" | "utf_32be" => return wide(false, &|c| (c as u32).to_be_bytes().to_vec()),
        "ascii" | "us_ascii" | "646" | "us" => Charset::First(0x7f),
        "latin_1" | "latin1" | "latin" | "l1" | "iso_8859_1" | "iso8859_1" | "8859" | "cp819" => Charset::First(0xff),
        _ => {
            let iso = key.strip_prefix("iso_8859_").or_else(|| key.strip_prefix("iso8859_"));
            let page = ["windows_", "cp", "ibm"].iter().find_map(|p| key.strip_prefix(p)).unwrap_or(&key);
            let known = |label: String| Encoding::for_label(label.as_bytes());
            let found = match (iso, page) {
                (Some(n), _) => known(format!("iso-8859-{n}")).map(Charset::Iso),
                (_, "866" | "874") => known(format!("cp{page}").replace("cp874", "windows-874")).map(Charset::Page),
                (_, n) if n.starts_with("125") => known(format!("windows-{n}")).map(Charset::Page),
                (_, "koi8_r") => Some(Charset::Page(encoding_rs::KOI8_R)),
                _ => None,
            };
            found.ok_or_else(|| format!("unknown encoding: {name}"))?
        }
    };
    if let Charset::Unicode = charset {
        return Ok(text.into());
    }
    let byte = |c: char| {
        let code = c as u32;
        let mapped = |set: &'static Encoding| {
            let mut buffer = [0; 4];
            let (bytes, _, is_unknown) = set.encode(c.encode_utf8(&mut buffer));
            bytes.first().copied().filter(|_| !is_unknown)
        };
        let is_control = (0x80..0xa0).contains(&code);
        match charset {
            Charset::Unicode => None,
            Charset::First(last) => (code <= last).then_some(code as u8),
            // Python's table of the Hebrew page has a gap that browsers fill.
            Charset::Page(set) => mapped(set).filter(|_| !is_control && c != '\u{5ba}'),
            Charset::Iso(_) if is_control => Some(code as u8),
            Charset::Iso(set) => mapped(set).filter(|b| !(0x80..0xa0).contains(b)),
        }
    };
    Ok(text.chars().map(|c| byte(c).unwrap_or(b'?')).collect())
}

/// Whether a folder already has the output of a document.
pub fn exists(folder: &Path, name: &str) -> bool {
    ["md", "html", "json"].iter().any(|ext| folder.join(format!("{name}.{ext}")).exists())
}

/// Writes the text, the metadata and the pictures.
pub fn save(rendered: &Rendered, folder: &Path, name: &str) -> Result<()> {
    let encoding = pyext::env::var("OUTPUT_ENCODING").unwrap_or_else(|| "utf-8".into());
    let write = |file: String, text: &str| -> Result<()> {
        Ok(std::fs::write(folder.join(file), encode_text(text, &encoding)?)?)
    };
    write(format!("{name}.{}", rendered.format.extension()), &rendered.text)?;
    write(format!("{name}_meta.json"), &pyjson::dumps(&rendered.metadata, Some(2)))?;
    for (file, image) in &rendered.images {
        std::fs::write(folder.join(file), encode_image(image)?)?;
    }
    Ok(())
}
