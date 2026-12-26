//! Token vocabularies of the line recognizers. Class 0 is the CTC blank and
//! class `i + 1` is token `i`: one character, or one LaTeX command.

use std::collections::HashMap;
use std::sync::LazyLock;

use pyext::{category, is_alpha, is_space};
use regex::Regex;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

/// `$...$` is math only when it holds LaTeX, so prices stay text.
static MATH_SPAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$[^$]*[\\^_{][^$]*\$").unwrap());
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\\[A-Za-z]+|\\[{}|,;! ]|.").unwrap());

/// One form for characters or runs that the image cannot tell apart.
pub fn canonical(text: &str) -> String {
    let mapped: String = text
        .nfc()
        .map(|c| match c {
            '\u{218}' => '\u{15e}',
            '\u{219}' => '\u{15f}',
            '\u{21a}' => '\u{162}',
            '\u{21b}' => '\u{163}',
            '\u{25aa}' | '\u{25cf}' | '\u{2219}' | '\u{2023}' | '\u{2043}' => '\u{2022}',
            c => c,
        })
        .collect();
    let quoted = mapped.replace("''", "\"").replace("``", "\"");
    // runs of 4 or more leader characters keep 3
    let mut out = String::with_capacity(quoted.len());
    let mut run = (None, 0);
    for c in quoted.chars() {
        run = if run.0 == Some(c) { (run.0, run.1 + 1) } else { (Some(c), 1) };
        if run.1 <= 3 || !"._-=·*~".contains(c) {
            out.push(c);
        }
    }
    out
}

pub struct Vocab {
    pub chars: Vec<String>,
    pub index: HashMap<String, usize>,
    has_commands: bool,
    /// Hangul syllables are read as jamo
    pub jamo: bool,
    pub space: Option<usize>,
}

impl Vocab {
    /// From the JSON text in `meta.json`.
    pub fn from_json(text: &str) -> crate::Result<Vocab> {
        let value: Value = serde_json::from_str(text)?;
        let chars: Vec<String> = value["chars"]
            .as_array()
            .ok_or("a vocabulary without chars")?
            .iter()
            .map(|c| c.as_str().unwrap_or_default().to_owned())
            .collect();
        let index: HashMap<String, usize> = chars.iter().enumerate().map(|(i, c)| (c.clone(), i + 1)).collect();
        Ok(Vocab {
            has_commands: chars.iter().any(|c| c.chars().count() > 1),
            jamo: index.contains_key("\u{1100}"),
            space: index.get(" ").copied(),
            chars,
            index,
        })
    }

    pub fn id(&self, token: &str) -> Option<usize> {
        self.index.get(token).copied()
    }

    pub fn has_char(&self, c: char) -> bool {
        self.index.contains_key(c.encode_utf8(&mut [0; 4]) as &str)
    }

    pub fn token(&self, id: usize) -> &str {
        &self.chars[id - 1]
    }

    /// The tokens of a text, a LaTeX command as one token when the vocabulary
    /// has it; spaces inside a `$...$` span are dropped.
    pub fn tokenize(&self, text: &str) -> Vec<String> {
        if !self.has_commands {
            return text.chars().map(String::from).collect();
        }
        let mut out = Vec::new();
        let mut position = 0;
        for m in MATH_SPAN.find_iter(text) {
            self.push_tokens(&text[position..m.start()], false, &mut out);
            self.push_tokens(m.as_str(), true, &mut out);
            position = m.end();
        }
        self.push_tokens(&text[position..], false, &mut out);
        out
    }

    fn push_tokens(&self, text: &str, math: bool, out: &mut Vec<String>) {
        for m in TOKEN.find_iter(text) {
            let t = m.as_str();
            if math && t.chars().all(is_space) {
                continue;
            }
            if self.index.contains_key(t) || t.chars().count() == 1 {
                out.push(t.to_owned());
            } else {
                out.extend(t.chars().map(String::from));
            }
        }
    }

    pub fn decode(&self, ids: impl IntoIterator<Item = usize>) -> String {
        let tokens: Vec<&str> =
            ids.into_iter().filter(|&i| i > 0 && i <= self.chars.len()).map(|i| self.token(i)).collect();
        if self.jamo {
            return tokens.concat().nfc().collect();
        }
        if !self.has_commands {
            return tokens.concat();
        }
        let mut out = String::new();
        for (k, t) in tokens.iter().enumerate() {
            out.push_str(t);
            // "\alpha" + "x" must not read back as "\alphax"
            let command = t.chars().count() > 2 && t.starts_with('\\') && t[1..].chars().all(is_alpha);
            if command && tokens.get(k + 1).and_then(|n| n.chars().next()).is_some_and(is_alpha) {
                out.push(' ');
            }
        }
        out
    }
}

/// `unicodedata.category(c)` starts with "M".
pub fn is_mark(c: char) -> bool {
    category(c).starts_with('M')
}
