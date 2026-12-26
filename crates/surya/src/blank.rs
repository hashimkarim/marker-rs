use imgops::Rgb;

/// From this value on a channel counts as white.
const WHITE: u8 = 245;
/// The share of white pixels above which a region is blank.
const WHITE_SHARE: f64 = 0.99;
/// The spread of values below which a region has one colour.
const ONE_COLOR: f64 = 8.0;

/// Whether an image is almost white, or almost of one colour. An image without
/// pixels is not blank.
pub fn is_blank_region(image: &Rgb) -> bool {
    if image.data.is_empty() {
        return false;
    }
    let count = image.data.len() as f64;
    let white = image.data.iter().filter(|p| p.iter().all(|&v| v >= WHITE)).count() as f64;
    if white / count > WHITE_SHARE {
        return true;
    }
    let spread = |channel: usize| {
        let values = || image.data.iter().map(|p| f64::from(p[channel]));
        let mean = values().sum::<f64>() / count;
        (values().fold(0.0, |sum, v| sum + (v - mean) * (v - mean)) / count).sqrt()
    };
    (0..3).map(spread).fold(0.0, f64::max) < ONE_COLOR
}
