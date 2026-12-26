//! Marker saves every image of a Word file again before it uses it.

use std::sync::LazyLock;

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use pictures::Pixels;
use regex::{Captures, Regex};

/// Replaces the images by what Pillow writes for them, and those it cannot
/// read or write by nothing.
pub fn save_again(html: &str) -> String {
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"data:([^;]+);base64,([^"'>\s]+)"#).unwrap());
    let engine = GeneralPurpose::new(
        &STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
    );
    let image = |found: &Captures| {
        let data = engine.decode(&found[2]).ok().and_then(|data| save(&data));
        data.map_or(String::new(), |data| format!("data:{};base64,{}", &found[1], engine.encode(data)))
    };
    URL.replace_all(html, image).into_owned()
}

/// `image.save(…, format=image.format)`. Formats without loss keep their
/// bytes: only the pixels matter here.
fn save(data: &[u8]) -> Option<Vec<u8>> {
    let picture = pictures::open(data).ok()?;
    match (pictures::format(data)?, &picture.pixels) {
        // Pillow has no writer for it.
        ("PSD", _) => None,
        ("JPEG" | "MPO", Pixels::Gray(_) | Pixels::Rgb(_)) => Some(imgops::encode_jpeg(&picture.pixels.to_rgb())),
        ("WEBP", Pixels::Rgb(image)) => imgops::encode_webp(image),
        _ => Some(data.to_vec()),
    }
}
