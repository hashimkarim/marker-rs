//! Numbers, lengths and colours in the attributes of SVG elements.

use std::sync::LazyLock;

use pyext::{parse_float, str_repr, strip};
use regex::Regex;

use super::{Error, Outcome};
use crate::css::color::{Color, Paint, parse_text};
use crate::matrix::Matrix;

pub fn stop<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Error::Stop(message.into()))
}

pub fn divide(a: f64, b: f64) -> Outcome<f64> {
    if b == 0.0 { stop("float division by zero") } else { Ok(a / b) }
}

pub fn number(text: &str) -> Outcome<f64> {
    parse_float(text).ok_or_else(|| Error::Stop(format!("could not convert string to float: {}", str_repr(text))))
}

/// Puts one space between numbers.
pub fn normalize(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        let c = match c {
            'E' => 'e',
            '\n' | '\r' | '\t' | ',' => ' ',
            '-' if !spaced.ends_with('e') => {
                if !spaced.ends_with(' ') {
                    spaced.push(' ');
                }
                '-'
            }
            c => c,
        };
        if c != ' ' || !spaced.ends_with(' ') {
            spaced.push(c);
        }
    }
    // Two dots cannot be in one number.
    let mut out = String::with_capacity(spaced.len());
    let mut rest = strip(&spaced);
    while let Some(dot) = rest.find('.') {
        let digits = &rest[dot + 1..];
        let end = digits.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(digits.len());
        out += &rest[..dot + 1 + end];
        rest = &digits[end..];
        if end > 0 && rest.starts_with('.') {
            out.push(' ');
        }
    }
    out + rest
}

/// The length in pixels that a text stands for, or zero.
pub fn size(text: Option<&str>, font_size: f64, reference: Option<f64>) -> Outcome<f64> {
    const UNITS: [(&str, f64); 7] = [
        ("px", 1.0),
        ("pt", 1.0 / 0.75),
        ("pc", 16.0),
        ("in", 96.0),
        ("cm", 96.0 / 2.54),
        ("mm", 96.0 / 25.4),
        ("q", 96.0 / 25.4 / 4.0),
    ];
    let Some(text) = text.filter(|t| !t.is_empty()) else { return Ok(0.0) };
    if let Some(value) = parse_float(text) {
        return Ok(value);
    }
    let text = normalize(text);
    let text = text.split(' ').next().unwrap_or_default();
    if let Some(value) = text.strip_suffix('%') {
        let Some(reference) = reference else { return stop("") };
        return Ok(number(value)? * reference / 100.0);
    } else if let Some(value) = text.strip_suffix("rem").or_else(|| text.strip_suffix("em")) {
        return Ok(font_size * number(value)?);
    } else if let Some(value) = text.strip_suffix("ex") {
        return Ok(font_size * number(value)? / 2.0);
    }
    for (unit, pixels) in UNITS {
        if let Some(value) = text.strip_suffix(unit) {
            return Ok(number(value)? * pixels);
        }
    }
    Ok(0.0)
}

pub fn alpha(text: Option<&str>) -> Outcome<f64> {
    let Some(text) = text else { return Ok(1.0) };
    let text = strip(text);
    let value = match text.strip_suffix('%') {
        Some(text) => number(strip(text))? / 100.0,
        None => number(text)?,
    };
    Ok(value.clamp(0.0, 1.0))
}

/// The name of an alpha value: Python has integers at both ends.
pub fn alpha_name(alpha: f64) -> String {
    if alpha == 0.0 || alpha == 1.0 { format!("{alpha:.0}") } else { pyext::float_repr(alpha) }
}

/// Takes the next two words from a text.
pub fn next_pair<'t>(text: &mut &'t str) -> Outcome<(&'t str, &'t str)> {
    let (x, rest) = text.split_once(' ').ok_or(Error::Point)?;
    let (y, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    *text = rest;
    Ok((x, y))
}

/// What follows `#` in an address, which can be in `url()`.
pub fn fragment(url: Option<&str>) -> String {
    let Some(mut url) = url.filter(|url| url.contains('#')) else { return String::new() };
    if let Some(inner) = url.strip_prefix("url(").and_then(|url| url.strip_suffix(')')) {
        url = inner;
        for quote in ['\'', '"'] {
            if let Some(inner) = url.strip_prefix(quote).and_then(|url| url.strip_suffix(quote)) {
                url = inner;
                break;
            }
        }
    }
    crate::url::split(url, "").fragment
}

pub fn color(text: &str) -> Outcome<Color> {
    match parse_text(text) {
        Some(Paint::Color(color)) => Ok(color),
        Some(Paint::Current) => stop("'str' object has no attribute 'alpha'"),
        None => Ok(Color::rgb([0.0; 3], 1.0)),
    }
}

/// The matrix of a `transform` attribute.
pub fn transform(text: &str, font_size: f64, diagonal: f64) -> Outcome<Matrix> {
    static FUNCTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\w+) ?\( ?(.*?) ?\)").unwrap_or_else(|e| panic!("{e}")));
    let mut matrix = Matrix::default();
    let text = normalize(text);
    for found in FUNCTION.captures_iter(&text) {
        let (_, [kind, values]) = found.extract();
        let mut values =
            values.split(' ').map(|v| size(Some(v), font_size, Some(diagonal))).collect::<Outcome<Vec<_>>>()?;
        let mut then = |new: Matrix| matrix = new.then(&matrix);
        let first = values[0];
        if kind == "matrix" {
            // Missing values are those of the identity.
            let mut all = Matrix::default().values();
            if values.len() > 6 {
                return stop("Matrix.__init__() takes from 1 to 8 positional arguments");
            }
            all[..values.len()].copy_from_slice(&values);
            then(Matrix::new(all));
        } else if kind == "rotate" {
            if let [_, x, y] = values[..] {
                then(Matrix::translation(x, y));
            }
            let angle = first.to_radians();
            then(Matrix::new([angle.cos(), angle.sin(), -angle.sin(), angle.cos(), 0.0, 0.0]));
            if let [_, x, y] = values[..] {
                then(Matrix::translation(-x, -y));
            }
        } else {
            let Some((name, axis)) = ["skew", "translate", "scale"]
                .into_iter()
                .find_map(|name| kind.strip_prefix(name).map(|axis| (name, axis)))
            else {
                continue;
            };
            if values.len() == 1 {
                values.push(if name == "scale" { first } else { 0.0 });
            }
            let mut values = values.into_iter();
            if matches!(axis, "X" | "")
                && let Some(x) = values.next()
            {
                then(match name {
                    "skew" => Matrix::new([1.0, 0.0, x.to_radians().tan(), 1.0, 0.0, 0.0]),
                    "translate" => Matrix::translation(x, 0.0),
                    _ => Matrix::scale(x, 1.0),
                });
            }
            if matches!(axis, "Y" | "")
                && let Some(y) = values.next()
            {
                then(match name {
                    "skew" => Matrix::new([1.0, y.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
                    "translate" => Matrix::translation(0.0, y),
                    _ => Matrix::scale(1.0, y),
                });
            }
        }
    }
    Ok(matrix)
}

pub fn invert(matrix: &Matrix) -> Outcome<Matrix> {
    if matrix.determinant() == 0.0 { stop("float division by zero") } else { Ok(matrix.invert()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_separated() {
        assert_eq!(normalize(" 1-2,\n3.5.25e-3E-4.5 "), "1 -2 3.5 .25e-3e-4.5");
        assert_eq!(normalize("1.2.3.4"), "1.2 .3 .4");
    }

    #[test]
    fn fragments_are_found() {
        assert_eq!(fragment(Some("url('#a')")), "a");
        assert_eq!(fragment(Some("x.svg#b")), "b");
        assert_eq!(fragment(Some("url(#c")), "c");
    }
}
