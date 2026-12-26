use crate::css::style::Style;

pub fn strut(_: &Style) -> (f64, f64) {
    (0.0, 0.0)
}

pub fn character_ratio(_: &Style, _: char) -> f64 {
    0.5
}
