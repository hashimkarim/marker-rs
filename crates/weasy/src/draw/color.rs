//! Colours that make lines look raised or lowered.

use crate::css::color::{Color, Space};

/// The colours of a line: ridges and grooves have two.
pub type Colors = [Color; 2];

/// `colorsys.rgb_to_hsv`
fn to_hsv([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if min == max {
        return [0.0, 0.0, max];
    }
    let range = max - min;
    let [rc, gc, bc] = [r, g, b].map(|c| (max - c) / range);
    let hue = if r == max {
        bc - gc
    } else if g == max {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    [(hue / 6.0).rem_euclid(1.0), range / max, max]
}

/// `colorsys.hsv_to_rgb`
fn from_hsv([h, s, v]: [f64; 3]) -> [f64; 3] {
    if s == 0.0 {
        return [v; 3];
    }
    let sector = (h * 6.0).trunc();
    let f = h * 6.0 - sector;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match sector as i64 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn change(color: Color, change: impl Fn([f64; 3]) -> [f64; 3]) -> Color {
    let channels = color.to(Space::Srgb).unwrap_or(color).coordinates;
    // The reference writes the colour as a text of percentages.
    let rounded = |value: f64| format!("{value:.6}").parse().unwrap_or(value);
    Color::rgb(from_hsv(change(to_hsv(channels))).map(|c| rounded(c) / 100.0), rounded(color.alpha).clamp(0.0, 1.0))
}

fn darken(color: Color) -> Color {
    change(color, |[h, s, v]| [h, s / 1.25, v / 1.5])
}

fn lighten(color: Color) -> Color {
    change(color, |[h, s, v]| [h, if s == 0.0 { 0.0 } else { 1.0 - (1.0 - s) / 1.25 }, 1.0 - (1.0 - v) / 1.5])
}

pub fn has_two_colors(style: &str) -> bool {
    matches!(style, "ridge" | "groove")
}

pub fn styled(style: &str, color: Color, side: usize) -> Colors {
    let is_top_or_left = matches!(side, crate::boxes::TOP | crate::boxes::LEFT);
    match style {
        "inset" | "outset" => [if is_top_or_left ^ (style == "inset") { lighten(color) } else { darken(color) }; 2],
        "ridge" | "groove" if is_top_or_left ^ (style == "ridge") => [lighten(color), darken(color)],
        "ridge" | "groove" => [darken(color), lighten(color)],
        _ => [color; 2],
    }
}
