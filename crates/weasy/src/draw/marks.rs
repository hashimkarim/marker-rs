//! The marks where printed pages are cut.

use pyext::float_repr;

use crate::images::Image;

/// Draws the marks around a page. `bleed` starts at the top and goes to the
/// right.
pub fn image(width: f64, height: f64, bleed: [f64; 4], has_crop: bool, has_cross: bool) -> Option<Image> {
    let [half_top, half_right, half_bottom, half_left] = bleed.map(|side| float_repr(side * 0.5));
    let [top, right, bottom, left] = bleed.map(float_repr);
    let (width, height) = (float_repr(width), float_repr(height));
    let mut svg = format!(
        r#"<svg height="{height}" width="{width}" fill="transparent" stroke="black" stroke-width="1"
            xmlns="http://www.w3.org/2000/svg">"#
    );
    if has_crop {
        svg += &format!(
            r#"
            <path d="M0,{top} h{half_left}" />
            <path d="M0,{top} h{half_right}" transform="translate({width},0) scale(-1,1)" />
            <path d="M0,{bottom} h{half_right}" transform="translate({width},{height}) scale(-1,-1)" />
            <path d="M0,{bottom} h{half_left}" transform="translate(0,{height}) scale(1,-1)" />
            <path d="M{left},0 v{half_top}" />
            <path d="M{right},0 v{half_bottom}" transform="translate({width},{height}) scale(-1,-1)" />
            <path d="M{left},0 v{half_bottom}" transform="translate(0,{height}) scale(1,-1)" />
            <path d="M{right},0 v{half_top}" transform="translate({width},0) scale(-1,1)" />
            "#
        );
    }
    if has_cross {
        svg += &format!(
            r#"
            <circle r="{half_top}" transform="scale(0.5) translate({width},{half_top}) scale(0.5)" />
            <path transform="scale(0.5) translate({width},0)" d=" M-{half_top},{half_top} h{top} M0,0 v{top}" />
            <circle r="{half_bottom}" transform=" translate(0,{height}) scale(0.5) translate({width},-{half_bottom}) scale(0.5)" />
            <path d="M-{half_bottom},-{half_bottom} h{bottom} M0,0 v-{bottom}" transform=" translate(0,{height}) scale(0.5) translate({width},0)" />
            <circle r="{half_left}" transform="scale(0.5) translate({half_left},{height}) scale(0.5)" />
            <path d="M{half_left},-{half_left} v{left} M0,0 h{left}" transform="scale(0.5) translate(0,{height})" />
            <circle r="{half_right}" transform=" translate({width},0) scale(0.5) translate(-{half_right},{height}) scale(0.5)" />
            <path d="M-{half_right},-{half_right} v{right} M0,0 h-{right}" transform=" translate({width},0) scale(0.5) translate(0,{height})" />
            "#
        );
    }
    svg += "</svg>";
    Image::of_text(&svg)
}
