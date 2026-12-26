use crate::unicode_data::RANGES;

fn entry(c: char) -> &'static (u32, [u8; 2], u8) {
    &RANGES[RANGES.partition_point(|r| r.0 <= c as u32) - 1]
}

/// Two-letter Unicode category, as `unicodedata.category` returns it.
pub fn category(c: char) -> &'static str {
    std::str::from_utf8(&entry(c).1).unwrap()
}

/// `str.isspace` for one character. Differs from [`char::is_whitespace`] in
/// the four ASCII separators U+001C..U+001F.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.isalpha` for one character.
pub fn is_alpha(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphabetic() } else { entry(c).1[0] == b'L' }
}

/// `str.isdigit` for one character.
pub fn is_digit(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_digit() } else { entry(c).2 & 1 != 0 }
}

/// `str.isnumeric` for one character.
pub fn is_numeric(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_digit() } else { entry(c).2 & 2 != 0 }
}

/// `str.isalnum` for one character.
pub fn is_alnum(c: char) -> bool {
    is_alpha(c) || is_numeric(c)
}

/// `str.isprintable` for one character.
pub fn is_printable(c: char) -> bool {
    entry(c).2 & 8 != 0
}

/// `s.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.rstrip()`.
pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `s.lstrip()`.
pub fn lstrip(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

/// `s.split()`.
pub fn split_ws(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_space).filter(|part| !part.is_empty())
}

/// `len(s)`.
pub fn len(s: &str) -> usize {
    s.chars().count()
}

/// `s[start:end]` by character, with non-negative clamped bounds.
pub fn slice(s: &str, start: usize, end: usize) -> &str {
    if end <= start {
        return "";
    }
    let mut indices = s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len()));
    let Some(from) = indices.nth(start) else { return "" };
    let to = indices.nth(end - start - 1).unwrap_or(s.len());
    &s[from..to]
}

/// `html.escape(s, quote=True)`.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slicing_is_by_character() {
        assert_eq!(slice("aébc", 1, 3), "éb");
        assert_eq!(slice("abc", 1, 99), "bc");
        assert_eq!(slice("abc", 5, 9), "");
        assert_eq!(slice("abc", 2, 1), "");
    }
}
