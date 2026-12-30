//! The characters of one line with their place on the page.

use pyext::{is_space, split_ws};
use unicode_normalization::UnicodeNormalization;

use crate::rtl;
use crate::vocab::Vocab;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// a class of the main recognizer
    Id(usize),
    /// one character of a text layer or of another recognizer
    Char(char),
    /// a longer token, or a line that the math reader read whole
    Text(String),
    /// inline LaTeX spliced into a line, and the tokens it replaced
    Formula(String, Vec<Token>),
    /// a space or an empty token that a splice added
    Pad(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: Kind,
    pub x: f64,
    /// place in the PDF's content order, for tokens of a text layer
    pub seq: Option<usize>,
}

impl Token {
    /// A token of any length; one character is always [`Kind::Char`].
    pub fn text(text: String, x: f64, seq: Option<usize>) -> Token {
        let mut chars = text.chars();
        let kind = match (chars.next(), chars.next()) {
            (Some(c), None) => Kind::Char(c),
            _ => Kind::Text(text),
        };
        Token { kind, x, seq }
    }

    pub fn is_id(&self) -> bool {
        matches!(self.kind, Kind::Id(_))
    }

    /// The token with the text of its vocabulary number instead of that.
    pub fn spelled(&self, vocab: &Vocab) -> Token {
        let Kind::Id(id) = self.kind else { return self.clone() };
        let text = vocab.decode([id]);
        Token::text(if text.is_empty() { " ".to_owned() } else { text }, self.x, None)
    }

    pub fn is_formula(&self) -> bool {
        matches!(self.kind, Kind::Formula(..))
    }

    /// The token's characters; none for a vocabulary id.
    pub fn push_to(&self, out: &mut String) {
        match &self.kind {
            Kind::Id(_) => {}
            Kind::Char(c) => out.push(*c),
            Kind::Text(s) | Kind::Formula(s, _) => out.push_str(s),
            Kind::Pad(s) => out.push_str(s),
        }
    }

    pub fn string(&self) -> String {
        let mut out = String::new();
        self.push_to(&mut out);
        out
    }

    /// The token's character, when it is just one.
    pub fn char(&self) -> Option<char> {
        match self.kind {
            Kind::Char(c) => Some(c),
            _ => None,
        }
    }

    /// `str.isspace()`
    pub fn all_space(&self) -> bool {
        match &self.kind {
            Kind::Char(c) => is_space(*c),
            Kind::Text(s) => !s.is_empty() && s.chars().all(is_space),
            _ => false,
        }
    }
}

/// Whether a token is the space of its line's alphabet.
pub fn is_blank(token: &Token, vocab: &Vocab) -> bool {
    match &token.kind {
        Kind::Id(i) => Some(*i) == vocab.space,
        Kind::Char(c) => *c == ' ',
        Kind::Pad(s) => *s == " ",
        Kind::Text(_) | Kind::Formula(..) => false,
    }
}

/// The text of a line's tokens. `rtl`: the page reads right to left.
pub fn decode(tokens: &[Token], vocab: &Vocab, rtl: bool) -> String {
    let Some(first) = tokens.first() else {
        return String::new();
    };
    if first.is_id() {
        return vocab.decode(tokens.iter().filter_map(|t| match t.kind {
            Kind::Id(i) => Some(i),
            _ => None,
        }));
    }
    // a formula stays one left-to-right unit: a private-use character holds its
    // place while the line turns
    let mut formulas = Vec::new();
    let mut joined = String::new();
    for t in tokens {
        if let Kind::Formula(latex, _) = &t.kind {
            joined.push(char::from_u32(0xE000 + formulas.len() as u32).unwrap());
            formulas.push(latex);
        } else {
            t.push_to(&mut joined);
        }
    }
    let mut text = split_ws(&joined).collect::<Vec<_>>().join(" ");
    if first.seq.is_none() {
        text = text.nfc().collect();
        if rtl::has_rtl(&text) {
            text = rtl::flip(&text, true, rtl.then_some(true));
        }
    }
    for (i, latex) in formulas.into_iter().enumerate() {
        text = text.replace(char::from_u32(0xE000 + i as u32).unwrap(), latex);
    }
    text
}

/// The line's tokens with those inside `[x0, x1]` replaced by one formula.
/// Each replaced character stays as an empty token, so gaps keep their size.
pub fn splice(tokens: &[Token], x0: f64, x1: f64, latex: &str) -> Vec<Token> {
    let blank = |t: &Token| matches!(t.kind, Kind::Char(' ') | Kind::Pad(" "));
    let mut left: Vec<Token> = tokens.iter().filter(|t| t.x < x0).cloned().collect();
    let right: Vec<Token> = tokens.iter().filter(|t| t.x > x1).cloned().collect();
    let inside: Vec<Token> = tokens.iter().filter(|t| x0 <= t.x && t.x <= x1).cloned().collect();
    let pad = |s, x| Token { kind: Kind::Pad(s), x, seq: None };
    let mut middle: Vec<Token> = inside.iter().filter(|t| !blank(t)).map(|t| pad("", t.x)).collect();
    middle.push(Token { kind: Kind::Formula(latex.to_owned(), inside), x: (x0 + x1) / 2.0, seq: None });
    middle.sort_by(|a, b| a.x.total_cmp(&b.x));
    if !left.last().is_some_and(blank) {
        left.push(pad(" ", x0));
    }
    left.extend(middle);
    if !right.first().is_some_and(blank) {
        left.push(pad(" ", x1));
    }
    left.extend(right);
    left
}

/// The tokens as the recognizer read them, before any splice.
pub fn unspliced(tokens: &[Token]) -> Vec<Token> {
    if !tokens.iter().any(Token::is_formula) {
        return tokens.to_vec();
    }
    let mut out: Vec<Token> =
        tokens.iter().filter(|t| !matches!(t.kind, Kind::Formula(..) | Kind::Pad(_))).cloned().collect();
    for t in tokens {
        if let Kind::Formula(_, held) = &t.kind {
            out.extend(held.iter().cloned());
        }
    }
    out.sort_by(|a, b| a.x.total_cmp(&b.x));
    out
}
