//! Does a PDF text layer say what its page shows? The recognizers read a few
//! pieces of layer lines, and a forced CTC alignment tells how much less likely
//! the layer's text is than their own best reading.

use pyext::{is_alpha, is_space, pairwise_sum};
use unicode_normalization::UnicodeNormalization;

use crate::rtl;
use crate::token::Token;
use crate::vocab::{Vocab, canonical, is_mark};

/// The classes that write one character of the layer; empty when the
/// recognizer cannot write it.
pub type Target = Vec<usize>;

/// The start of a line's layer tokens: about `n` characters, cut at the first
/// word gap after them. Also the x of the cut, unless it is the whole line.
pub fn snippet(tokens: &[Token], n: usize) -> (Vec<Token>, Option<f64>) {
    let mut chars: Vec<(f64, char)> =
        tokens.iter().filter(|t| !t.all_space()).filter_map(|t| Some((t.x, t.char()?))).collect();
    chars.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    if chars.len() <= n {
        return (tokens.to_vec(), None);
    }
    let spaces: Vec<f64> = tokens.iter().filter(|t| t.all_space()).map(|t| t.x).collect();
    let is_gap = |k: &usize| spaces.iter().any(|&s| chars[k - 1].0 <= s && s < chars[*k].0);
    let mut k = (n..chars.len().min(2 * n)).find(is_gap).unwrap_or(n);
    // a combining mark is drawn on the letter before it
    while k < chars.len() && is_mark(chars[k].1) {
        k += 1;
    }
    if k >= chars.len() {
        return (tokens.to_vec(), None);
    }
    let cut = (chars[k - 1].0 + chars[k].0) / 2.0;
    (tokens.iter().filter(|t| t.x < cut).cloned().collect(), Some(cut))
}

/// The layer's text as a recognizer reads the line: words keep the layer's
/// order inside and stand in page order.
pub fn layer_text(tokens: &[Token], rtl: bool) -> String {
    let mut words: Vec<Vec<&Token>> = Vec::new();
    for t in tokens {
        if t.all_space() {
            if words.last().is_some_and(|w| !w.is_empty()) {
                words.push(Vec::new());
            }
            continue;
        }
        if words.last().is_none_or(|w| w.first().is_some_and(|f| f.seq != t.seq)) {
            words.push(Vec::new());
        }
        words.last_mut().unwrap().push(t);
    }
    words.retain(|w| !w.is_empty());
    let key = |w: &Vec<&Token>| {
        let xs = w.iter().map(|t| t.x);
        if rtl { -xs.fold(f64::NEG_INFINITY, f64::max) } else { xs.fold(f64::INFINITY, f64::min) }
    };
    words.sort_by(|a, b| key(a).total_cmp(&key(b)));
    let words: Vec<String> = words
        .iter()
        .map(|w| {
            let mut s = String::new();
            w.iter().for_each(|t| t.push_to(&mut s));
            s
        })
        .collect();
    words.join(" ")
}

fn has_jamo(vocab: &Vocab, c: char) -> bool {
    vocab.jamo && std::iter::once(c).nfd().all(|j| vocab.has_char(j))
}

/// Whether a recognizer knows a letter, a Hangul syllable by its jamo.
pub fn knows(vocab: &Vocab, c: char) -> bool {
    vocab.has_char(c) || std::iter::once(c).nfd().all(|j| vocab.has_char(j))
}

/// Whether a recognizer can write at least 90% of the text's letters.
pub fn writes(text: &str, vocab: &Vocab) -> bool {
    let letters: Vec<char> = canonical(text).chars().filter(|&c| is_alpha(c)).collect();
    let known = letters.iter().filter(|&&c| vocab.has_char(c) || has_jamo(vocab, c)).count();
    letters.is_empty() || known as f64 >= 0.9 * letters.len() as f64
}

/// The letter a precomposed character is built on.
fn base_letter(c: char) -> Option<char> {
    let mut parts = std::iter::once(c).nfd();
    let base = parts.next()?;
    let marks: Vec<char> = parts.collect();
    (!marks.is_empty() && is_alpha(base) && marks.iter().all(|&m| is_mark(m))).then_some(base)
}

/// Per token of a layer text, the classes that count as writing it: the
/// character in either case, with or without its accent.
pub fn target_ids(text: &str, vocab: &Vocab, visual: bool) -> Vec<Target> {
    let text = if rtl::has_rtl(text) { rtl::normalize(text) } else { text.to_owned() };
    let mut text = canonical(&text);
    if visual {
        text = rtl::flip(&text, true, None);
    }
    let mut out = Vec::new();
    for token in vocab.tokenize(&text) {
        let mut chars = token.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let mut forms = vec![token.to_uppercase(), token.to_lowercase()];
        if let Some(b) = single.and_then(base_letter) {
            forms.extend([b.to_string(), b.to_uppercase().collect(), b.to_lowercase().collect()]);
        }
        let mut ids: Target = Vec::new();
        for id in std::iter::once(&token).chain(&forms).filter_map(|f| vocab.id(f)) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        match single {
            Some(c) if ids.is_empty() && has_jamo(vocab, c) => {
                out.extend(
                    std::iter::once(c).nfd().filter_map(|j| vocab.id(j.encode_utf8(&mut [0; 4]))).map(|i| vec![i]),
                );
            }
            _ => out.push(ids),
        }
    }
    out
}

/// A recognizer's per-frame outputs for one line and the layer's text.
pub struct Alignment {
    /// log-probability of the blank per frame
    pub blank: Vec<f32>,
    /// the most likely classes per frame, best first
    pub top: Vec<Vec<(f32, usize)>>,
    pub targets: Vec<Target>,
}

/// Per item, the log-probability per token by which the best alignment of its
/// targets falls below the best path. 0 without targets, infinite when they do
/// not fit the frames.
pub fn forced_gaps(items: &[Alignment]) -> Vec<f64> {
    let is_run = |i: &&Alignment| !i.targets.is_empty() && !i.blank.is_empty();
    // the reference sums over a batch padded to its longest item
    let longest = items.iter().filter(is_run).map(|i| i.blank.len()).max().unwrap_or(0);
    items.iter().map(|i| if is_run(&i) { forced_gap(i, longest) } else { 0.0 }).collect()
}

fn forced_gap(item: &Alignment, padded: usize) -> f64 {
    const NONE: f64 = f64::NEG_INFINITY;
    let n = item.targets.len();
    let states = 2 * n + 1;
    // a token may follow the one before it directly unless they share a class
    let can_skip: Vec<bool> = (0..states)
        .map(|s| {
            s >= 3 && s % 2 == 1 && {
                let (a, b) = (&item.targets[s / 2], &item.targets[s / 2 - 1]);
                !a.iter().any(|id| b.contains(id))
            }
        })
        .collect();
    let score = |t: usize, s: usize| {
        if s.is_multiple_of(2) {
            return item.blank[t] as f64;
        }
        let top = &item.top[t];
        top.iter()
            .find(|(_, class)| item.targets[s / 2].contains(class))
            .map_or(top[top.len() - 1].0 as f64 - 1.0, |v| v.0 as f64)
    };
    let mut path = vec![NONE; states];
    path[0] = score(0, 0);
    path[1] = score(0, 1);
    for t in 1..item.blank.len() {
        for s in (0..states).rev() {
            let mut v = path[s];
            if s >= 1 {
                v = v.max(path[s - 1]);
            }
            if can_skip[s] {
                v = v.max(path[s - 2]);
            }
            path[s] = if v == NONE { NONE } else { v + score(t, s) };
        }
    }
    let end = path[2 * n].max(path[2 * n - 1]);
    if !end.is_finite() {
        return f64::INFINITY;
    }
    let mut best: Vec<f64> = item.top.iter().map(|top| top[0].0 as f64).collect();
    best.resize(padded, 0.0);
    (pairwise_sum(&best) - end) / n as f64
}

/// Whether the text of layer runs is in scripts the recognizers read.
pub fn readable<'a>(texts: impl Iterator<Item = &'a str>, vocabs: &[&Vocab]) -> bool {
    let letters: Vec<char> = texts.flat_map(str::chars).filter(|&c| is_alpha(c)).collect();
    let known = letters.iter().filter(|&&c| vocabs.iter().any(|v| knows(v, c))).count();
    letters.is_empty() || known as f64 >= 0.9 * letters.len() as f64
}

/// Most strong characters are right-to-left.
pub fn right_to_left<'a>(tokens: impl Iterator<Item = &'a Token>) -> bool {
    use pyext::Bidi;
    let (mut rtl, mut ltr) = (0, 0);
    for c in tokens.filter_map(Token::char).filter(|&c| !is_space(c)) {
        match pyext::bidirectional(c) {
            Bidi::R | Bidi::Al => rtl += 1,
            Bidi::L => ltr += 1,
            _ => {}
        }
    }
    rtl > ltr
}
