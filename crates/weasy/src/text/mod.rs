//! Text: measuring it, splitting it into lines, and its fonts.

pub mod ffi;
pub mod fonts;
pub mod hyphenate;
pub mod layout;
pub mod tables;
mod woff;
mod woff2;

use std::fmt::Write;

pub use fonts::Fonts;
pub use layout::{Layout, Line, split_first_line};

use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::Value;

/// The quotes of a language, that open and that close.
pub fn quotes(language: &str) -> (&'static [&'static str], &'static [&'static str]) {
    let exact = tables::QUOTES.iter().find(|(key, ..)| *key == language);
    match exact.or_else(|| tables::QUOTES.iter().rev().find(|(key, ..)| language.starts_with(key))) {
        Some((_, open, close)) => (open, close),
        None => (&["“", "‘"], &["”", "’"]),
    }
}

/// All values that choose a font.
fn font_key(style: &Style) -> String {
    let mut key = String::new();
    for property in [
        P::FontFamily,
        P::FontStyle,
        P::FontStretch,
        P::FontWeight,
        P::FontVariantLigatures,
        P::FontVariantPosition,
        P::FontVariantCaps,
        P::FontVariantNumeric,
        P::FontVariantAlternates,
        P::FontVariantEastAsian,
        P::FontFeatureSettings,
        P::FontVariationSettings,
        P::FontLanguageOverride,
        P::Lang,
    ] {
        let _ = write!(key, "{:?} ", style.get(property));
    }
    key
}

/// The height of a line and its baseline.
pub fn strut(style: &Style, fonts: &Fonts) -> (f64, f64) {
    let size = style.num(P::FontSize);
    if size == 0.0 {
        return (0.0, 0.0);
    }
    let line_height = style.get(P::LineHeight);
    let key = format!("{}{size} {line_height:?}", font_key(style));
    if let Some(strut) = fonts.struts.borrow().get(&key) {
        return *strut;
    }
    let mut layout = Layout::new(fonts, style, 0.0, None);
    layout.set_text(" ", false);
    let (_, text_height) = layout.first_line().size(style);
    let baseline = layout.baseline();
    let strut = if line_height.is("normal") {
        (text_height, baseline)
    } else {
        let height = match line_height.tagged("NUMBER") {
            Some(factor) => factor.num() * size,
            None => line_height.at(1).num(),
        };
        (height, baseline + (height - text_height) / 2.0)
    };
    fonts.struts.borrow_mut().insert(key, strut);
    strut
}

/// How wide `0` is or how high `x` is, in a font of size 1.
pub fn character_ratio(style: &Style, character: char) -> f64 {
    let key = format!("{character}{}", font_key(style));
    if let Some(ratio) = style.context.ratios.borrow().get(&key) {
        return *ratio;
    }
    // Other values must not be asked for: they may be waiting for this one.
    let style = style.copy();
    style.set(P::LetterSpacing, Value::Word("normal".into()));
    style.set(P::WordSpacing, Value::Int(0));
    style.set(P::FontSize, Value::Num(1000.0));
    let fonts = Fonts::of_system();
    let mut layout = Layout::new(&fonts, &style, 0.0, None);
    layout.set_text(character.encode_utf8(&mut [0; 4]), false);
    let (ink, logical) = layout.first_line().extents();
    let measure = if character == 'x' { -ink.y } else { logical.width };
    let ratio = pyext::round_n(f64::from(measure) / ffi::SCALE / 1000.0, 5);
    let ratio = if ratio == 0.0 { 0.5 } else { ratio };
    style.context.ratios.borrow_mut().insert(key, ratio);
    ratio
}
