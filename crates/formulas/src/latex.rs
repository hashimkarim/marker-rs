//! The model's tokens as LaTeX: `UniMERNetDecode` of PaddleX.

use std::path::Path;
use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};
use indra::{Result, read_json};

/// Stands for a space that has to stay.
const KEPT: &str = "XXXXXXX";

/// The vocabulary, and the part of it that the smaller model has.
pub const FILES: [&str; 2] = ["PP-FormulaNet_plus-M_inference.json", "original_ids.npy"];

pub struct Tokens {
    /// The bytes of each token of the smaller vocabulary; none for a special
    /// one.
    bytes: Vec<Vec<u8>>,
    pub start: usize,
    pub end: usize,
}

/// The bytes that the characters of a vocabulary entry stand for: those that
/// can be printed for themselves, the others from U+0100 on.
fn token_bytes(token: &str) -> Option<Vec<u8>> {
    let is_plain = |b: &u8| matches!(b, 33..=126 | 161..=172 | 174..=255);
    let others: Vec<u8> = (0..=255).filter(|b| !is_plain(b)).collect();
    let byte = |c: char| match u8::try_from(c as u32) {
        Ok(b) => Some(b).filter(is_plain),
        Err(_) => others.get((c as usize).checked_sub(256)?).copied(),
    };
    token.chars().map(byte).collect()
}

impl Tokens {
    pub fn load(dir: &Path) -> Result<Tokens> {
        let config = read_json(&dir.join(FILES[0]))?;
        let tokenizer = &config["PostProcess"]["character_dict"]["fast_tokenizer_file"];
        let vocabulary = tokenizer["model"]["vocab"].as_object().ok_or("the formula reader has no vocabulary")?;
        let special: Vec<&str> =
            tokenizer["added_tokens"].as_array().into_iter().flatten().filter_map(|t| t["content"].as_str()).collect();
        let mut all = vec![Vec::new(); vocabulary.len()];
        for (token, id) in vocabulary.iter().filter(|(t, _)| !special.contains(&t.as_str())) {
            let bytes = token_bytes(token).ok_or_else(|| format!("no bytes for the token {token}"))?;
            *id.as_u64().and_then(|id| all.get_mut(id as usize)).ok_or("a token has no number")? = bytes;
        }
        // An array of 32-bit integers after a header with its length: for each
        // token that is left the number it had.
        let file = std::fs::read(dir.join(FILES[1]))?;
        let header = file.get(8..10).map_or(0, |n| usize::from(n[0]) + 256 * usize::from(n[1]));
        let numbers = file.get(10 + header..).unwrap_or_default().as_chunks().0;
        let numbers: Vec<usize> = numbers.iter().map(|b| i32::from_le_bytes(*b) as usize).collect();
        let place = |token: usize| numbers.iter().position(|&n| n == token).ok_or("a special token is missing");
        Ok(Tokens {
            start: place(0)?,
            end: place(2)?,
            bytes: numbers.iter().map(|&n| all.get(n).cloned().unwrap_or_default()).collect(),
        })
    }

    pub fn latex(&self, ids: &[usize]) -> String {
        let bytes: Vec<u8> = ids.iter().filter_map(|&id| self.bytes.get(id)).flatten().copied().collect();
        clean(&String::from_utf8_lossy(&bytes))
    }
}

/// Names without the spaces between their letters, which PaddleX leaves there
/// and which show nothing: `\operatorname{l o g}`.
pub fn join_names(latex: &str) -> String {
    NAME.replace_all(latex, |found: &Captures| found[0].replace(' ', "")).into_owned()
}

macro_rules! patterns {
    ($($name:ident = $pattern:expr;)*) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());)*
    };
}

patterns! {
    NAME = r"\\(?:operatorname\*?|math(?:rm|sf|bf|it|tt))\{[a-zA-Z](?: [a-zA-Z])+\}";
    CHINESE = r"\\text\s*\{([^{}]*[\x{4e00}-\x{9fff}]+[^{}]*)\}";
    TEXT = r"\\(?:operatorname|mathrm|text|mathbf)\s?\*? \{.*?\}";
    COMMAND = r"(\\[a-zA-Z]+)\s(?=\w)|\\[a-zA-Z]+\s(?=\})";
    SIGN_SIGN = r"(?!\\ )([\W_^\d])\s+?([\W_^\d])";
    SIGN_LETTER = r"(?!\\ )([\W_^\d])\s+?([a-zA-Z])";
    LETTER_SIGN = r"([a-zA-Z])\s+?([\W_^\d])";
}

/// Chinese text on its own, repaired characters, no more spaces than needed.
fn clean(text: &str) -> String {
    let text = CHINESE.replace_all(text, "$1").replace('"', "");
    without_spaces(&ftfy::fix_text(&text))
}

/// `UniMERNetDecode.normalize`
fn without_spaces(text: &str) -> String {
    let mut out = text.to_owned();
    // A text with a command in it loses all other spaces of the formula, too.
    // Python then replaces these texts, but finds none without its space.
    for text in TEXT.find_iter(text).flatten() {
        for found in COMMAND.captures_iter(text.as_str()).flatten() {
            let command = found.get(1).map_or("", |m| m.as_str());
            if !matches!(command, "" | r"\operatorname" | r"\mathrm" | r"\text" | r"\mathbf") {
                out = out.replace(command, &format!("{command}{KEPT}")).replace(' ', "");
            }
        }
    }
    loop {
        let mut next = SIGN_SIGN.replace_all(&out, "$1$2").into_owned();
        next = SIGN_LETTER.replace_all(&next, "$1$2").into_owned();
        next = LETTER_SIGN.replace_all(&next, "$1$2").into_owned();
        if next == out {
            return out.replace(KEPT, " ");
        }
        out = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // What PaddleX's `post_process` makes of the same texts.
    #[test]
    fn spaces_stay_only_between_letters() {
        assert_eq!(clean(r"\frac { a } { b } + \alpha x"), r"\frac{a}{b}+\alpha x");
        assert_eq!(clean(r"a \ b"), r"a\ b");
        assert_eq!(clean(r"\mathrm { \alpha x } y z"), r"\mathrm{\alpha x}yz");
        assert_eq!(clean("\\text { 中 文 } \"x\""), " 中 文 x");
    }

    #[test]
    fn letters_of_a_name_stand_together() {
        assert_eq!(join_names(r"\operatorname{l o g}a\ b\text{l o g}"), r"\operatorname{log}a\ b\text{l o g}");
    }

    #[test]
    fn tokens_stand_for_bytes() {
        assert_eq!(token_bytes("Ġ\\frac").unwrap(), b" \\frac");
        assert_eq!(token_bytes("ä¸Ń").unwrap(), "中".as_bytes());
    }
}
