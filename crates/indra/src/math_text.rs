//! Text rules for lines that MathRec reads as LaTeX: which readings hold math,
//! and how a reading keeps the prose of the plain line.

use std::collections::HashMap;
use std::sync::LazyLock;

use pyext::difflib::{SequenceMatcher, Tag};
use pyext::{
    category, is_alpha, is_combining, is_digit, is_latin_named, is_space, is_upper, lstrip, rstrip, split_ws, strip,
};
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

const SPLICE_MIN_SEGMENT: f64 = 0.5;
const SPLICE_MIN_LINE: f64 = 0.6;

const STYLES: &str =
    "mathrm mathbf mathit mathsf mathtt mathcal mathbb boldsymbol textbf textit textrm text operatorname quad qquad";
/// Commands that write one symbol which plain text has as well.
const SYMBOLS: &str = "pm mp times cdot div leq geq le ge neq ne approx sim simeq equiv rightarrow leftarrow to \
                       uparrow downarrow longrightarrow circ degree ldots cdots dots prime bullet star ast mid vert \
                       Rightarrow Leftarrow Leftrightarrow leftrightarrow";

fn listed(names: &str, name: &str) -> bool {
    names.split_ascii_whitespace().any(|n| n == name)
}

fn letters_len(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_alphabetic).count()
}

fn without_symbols(span: &str) -> String {
    let mut out = String::with_capacity(span.len());
    let mut rest = span;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let n = letters_len(&rest[at + 1..]);
        if listed(SYMBOLS, &rest[at + 1..at + 1 + n]) {
            rest = &rest[at + 1 + n..];
        } else {
            out.push('\\');
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn without_style(span: &str) -> String {
    let mut out = String::with_capacity(span.len());
    let mut rest = span;
    while let Some(c) = rest.chars().next() {
        if c == '\\' {
            let word = |c: char| c == '_' || pyext::is_alnum(c);
            let n = rest[1..].find(|c| !word(c)).unwrap_or(rest.len() - 1);
            if listed(STYLES, &rest[1..1 + n]) {
                rest = &rest[1 + n..];
                continue;
            }
            if n == 0 && rest[1..].starts_with([',', ';', ':', '!', ' ', '%', '#', '&', '$']) {
                rest = &rest[2..];
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        if !matches!(c, '{' | '}' | '~') && !is_space(c) {
            out.push(c);
        }
    }
    out
}

/// A `$...$` span holds a command, a superscript or a subscript once styling,
/// spacing and plain symbols are gone.
pub fn has_math(text: &str) -> bool {
    text.split('$').skip(1).step_by(2).any(|span| without_style(&without_symbols(span)).contains(['\\', '^', '_']))
}

/// An accent written as math over one letter.
static ACCENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*\\(?:hat|bar|dot|ddot|tilde|acute|grave|breve|check)\s*\{\s*\\?[A-Za-z]{1,8}\s*\}\s*$").unwrap()
});

/// `\` and a letter
fn has_command(text: &str) -> bool {
    text.as_bytes().windows(2).any(|w| w[0] == b'\\' && w[1].is_ascii_alphabetic())
}

fn lower(c: char) -> String {
    c.to_lowercase().collect()
}

/// A character without its accents, in lower case.
fn fold(c: char) -> String {
    lower(std::iter::once(c).nfkd().find(|&x| !is_combining(x)).unwrap_or(c))
}

fn is_accented(c: char) -> bool {
    fold(c) != lower(c)
}

/// The line's text when MathRec's reading replaces the plain one: the reading
/// holds math and no LaTeX outside its spans.
fn accept_math(reading: &str, draft: &str) -> Option<String> {
    let parts: Vec<&str> = reading.split('$').collect();
    if parts.iter().step_by(2).any(|p| has_command(p)) {
        return None;
    }
    let accented = draft.chars().any(|c| is_alpha(c) && is_accented(c));
    let spans: String = parts
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|s| !(accented && ACCENT.is_match(s)))
        .map(|s| format!("${s}$"))
        .collect();
    has_math(&spans).then(|| restore_accents(reading, draft))
}

/// MathRec's reading with the accents of the plain reading in its prose.
fn restore_accents(reading: &str, draft: &str) -> String {
    if strip(draft).is_empty() {
        return reading.to_owned();
    }
    let mut chars: Vec<char> = reading.chars().collect();
    let mut in_math = false;
    let mut at = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '$' {
            in_math = !in_math;
        } else if !in_math && is_alpha(c) {
            at.push(i);
        }
    }
    let plain: Vec<char> = draft.chars().filter(|&c| is_alpha(c)).collect();
    if at.is_empty() || plain.is_empty() {
        return reading.to_owned();
    }
    let a: Vec<String> = at.iter().map(|&i| fold(chars[i])).collect();
    let b: Vec<String> = plain.iter().map(|&c| fold(c)).collect();
    for (tag, a, b) in SequenceMatcher::new(&a, &b, false).opcodes() {
        if tag == Tag::Equal || (tag == Tag::Replace && a.len() == b.len() && b.len() <= 2) {
            for (i, j) in a.zip(b) {
                if is_accented(plain[j]) {
                    chars[at[i]] = plain[j];
                }
            }
        }
    }
    chars.into_iter().collect()
}

/// One character for the alignment: look-alike letters of Latin, Cyrillic and
/// Greek as one Latin letter.
fn look(c: char) -> String {
    const FROM: &str = "авсеһіјкмнорѕтухьԁԛԝгєαβεηικνορτυχωϲϳıȷłđðħŧøœæßþƿəɛɔ";
    const TO: &str = "abcehijkmhopstyxbdqwreabenikvoptuxwcjijlddhtooabppeeo";
    static MAP: LazyLock<HashMap<char, char>> = LazyLock::new(|| FROM.chars().zip(TO.chars()).collect());
    fold(c).chars().map(|c| MAP.get(&c).copied().unwrap_or(c)).collect()
}

/// Alignment units of a text (folded unit, start, end), without spaces and
/// without the structure of `$...$` spans.
fn units(text: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let start = at;
        let n = if c == '\\' { letters_len(&text[at + 1..]) } else { 0 };
        if n > 0 {
            at += 1 + n;
            let name = &text[start + 1..at];
            if listed(STYLES, name) {
                continue;
            }
            let greek = name.strip_prefix("var").filter(|r| !r.is_empty()).unwrap_or(name);
            let letter =
                if greek.bytes().all(|b| b.is_ascii_lowercase()) { pyext::greek_small_letter(greek) } else { None };
            out.push((letter.map_or_else(|| text[start..at].to_owned(), look), start, at));
            continue;
        }
        at += c.len_utf8();
        if !is_space(c) && !matches!(c, '{' | '}' | '^' | '_' | '~' | '\\') {
            out.push((look(c), start, at));
        }
    }
    out
}

/// Whether `text` has a non-ASCII letter more often than `other` has it.
fn has_more_letters(text: &str, other: &str) -> bool {
    let mut counts: HashMap<char, i32> = HashMap::new();
    let letters = |s: &str| s.chars().filter(|&c| is_alpha(c) && !c.is_ascii()).collect::<Vec<_>>();
    for c in letters(text) {
        *counts.entry(c).or_default() += 1;
    }
    for c in letters(other) {
        *counts.entry(c).or_default() -= 1;
    }
    counts.values().any(|&n| n > 0)
}

struct Segment {
    prose: bool,
    text: String,
    today: String,
}

/// MathRec's reading with its prose taken from the plain reading, where that
/// lost letters. `today`: the text without the splice.
fn splice_prose(reading: &str, draft: &str, today: String) -> String {
    if strip(draft).is_empty() || !has_more_letters(draft, "") || !reading.contains('$') {
        return today;
    }
    let parts: Vec<&str> = reading.split('$').collect();
    let today_parts: Vec<&str> = today.split('$').collect();
    if parts.len() != today_parts.len() || parts.len().is_multiple_of(2) {
        return today;
    }
    let accented = draft.chars().any(|c| is_alpha(c) && is_accented(c));
    let mut segments: Vec<Segment> = Vec::new();
    for (k, (&p, &t)) in parts.iter().zip(&today_parts).enumerate() {
        let span = k % 2 == 1;
        if span && !(accented && ACCENT.is_match(p)) {
            segments.push(Segment { prose: false, text: p.to_owned(), today: t.to_owned() });
            continue;
        }
        let (p, t) = if span { (format!("${p}$"), format!("${t}$")) } else { (p.to_owned(), t.to_owned()) };
        match segments.last_mut() {
            Some(last) if last.prose => {
                last.text += &p;
                last.today += &t;
            }
            _ => segments.push(Segment { prose: true, text: p, today: t }),
        }
    }
    if !segments.iter().any(|s| s.prose && s.text.chars().any(is_alpha)) {
        return today;
    }
    // units of the reading and the segment of each
    let mut ours: Vec<String> = Vec::new();
    let mut owner: Vec<usize> = Vec::new();
    for (n, s) in segments.iter().enumerate() {
        if s.prose {
            for (k, piece) in s.text.split('$').enumerate() {
                if k % 2 == 1 {
                    ours.push("\0".to_owned()); // an accent span stands for one letter
                } else {
                    ours.extend(piece.chars().filter(|&c| !is_space(c)).map(look));
                }
            }
        } else {
            ours.extend(units(&s.text).into_iter().map(|u| u.0));
        }
        owner.resize(ours.len(), n);
    }
    let plain = units(draft);
    let theirs: Vec<String> = plain.iter().map(|u| u.0.clone()).collect();
    // per unit: the plain units [start, end) it stands for
    let mut start = vec![0; ours.len()];
    let mut end = vec![0; ours.len()];
    let mut hit = vec![false; ours.len()];
    for (tag, a, b) in SequenceMatcher::new(&ours, &theirs, false).opcodes() {
        if tag == Tag::Equal {
            for (i, j) in a.zip(b) {
                (start[i], end[i], hit[i]) = (j, j + 1, true);
            }
            continue;
        }
        let kinds: Vec<bool> = a.clone().map(|i| segments[owner[i]].prose).collect();
        let cut = kinds.iter().position(|&k| k != kinds[0]).filter(|&c| kinds[c..].iter().all(|&k| k == kinds[c]));
        for i in a.clone() {
            let r = i - a.start;
            (start[i], end[i]) = match cut {
                None => (b.start + r * b.len() / a.len(), b.start + (r + 1) * b.len() / a.len()),
                Some(cut) if kinds[0] => {
                    let middle = b.start + cut.min(b.len());
                    if r < cut { ((b.start + r).min(middle), (b.start + r + 1).min(middle)) } else { (middle, b.end) }
                }
                Some(cut) => {
                    let middle = b.end - (kinds.len() - cut).min(b.len());
                    if r < cut {
                        (b.start, middle)
                    } else {
                        ((middle + r - cut).min(b.end), (middle + r - cut + 1).min(b.end))
                    }
                }
            };
        }
    }
    let prose: Vec<usize> = (0..ours.len()).filter(|&i| segments[owner[i]].prose).collect();
    let hits = |ids: &[usize]| ids.iter().filter(|&&i| hit[i]).count() as f64;
    if prose.is_empty() || hits(&prose) < SPLICE_MIN_LINE * prose.len() as f64 {
        return today;
    }
    let mut out = String::new();
    for (n, s) in segments.iter().enumerate() {
        if !s.prose {
            out.push('$');
            out.push_str(&s.today);
            out.push('$');
            continue;
        }
        let ids: Vec<usize> = prose.iter().copied().filter(|&i| owner[i] == n).collect();
        let (lo, hi) = match (ids.first(), ids.last()) {
            (Some(&a), Some(&b)) => (start[a], end[b]),
            _ => (0, 0),
        };
        let taken = if hi > lo { &draft[plain[lo].1..plain[hi - 1].2] } else { "" };
        if !has_more_letters(taken, &s.today) {
            out.push_str(&s.today);
            continue;
        }
        let count = ids.len() as f64;
        if hits(&ids) < SPLICE_MIN_SEGMENT * count || !(0.5..=2.0).contains(&((hi - lo) as f64 / count)) {
            return today;
        }
        out.push_str(&s.text[..s.text.len() - lstrip(&s.text).len()]);
        out.push_str(taken);
        out.push_str(&s.text[rstrip(&s.text).len()..]);
    }
    out
}

/// Whether MathRec may read a line with this text: words of other scripts do
/// not outweigh its Latin letters.
pub fn latin_line(text: &str) -> bool {
    let (mut latin, mut other, mut run) = (0, 0, 0);
    for c in text.chars().chain([' ']) {
        if category(c).starts_with('M') {
            run += usize::from(run > 0);
            continue;
        }
        if is_alpha(c) && !is_latin_named(c) {
            run += 1;
            continue;
        }
        if run >= 2 {
            other += run;
        }
        run = 0;
        latin += usize::from(is_alpha(c));
    }
    latin > other || other == 0
}

/// MathRec's tokens as text; math tokens are joined by spaces.
pub fn detokenize<'a>(tokens: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    let mut math: Vec<&str> = Vec::new();
    let mut in_math = false;
    for t in tokens {
        if t == "$" {
            if in_math {
                out += &format!("${}$", math.join(" "));
                math.clear();
            }
            in_math = !in_math;
        } else if in_math {
            math.push(t);
        } else {
            out.push_str(t);
        }
    }
    if in_math && !math.is_empty() {
        out += &format!("${}$", math.join(" "));
    }
    split_ws(&out).collect::<Vec<_>>().join(" ")
}

fn is_signature(c: char) -> bool {
    c.is_ascii_alphanumeric() || "+-=<>()/".contains(c)
}

/// The characters of a LaTeX reading that a plain reading has too.
fn reading_signature(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let n = if c == '\\' { letters_len(&rest[1..]) } else { 0 };
        rest = &rest[c.len_utf8() + n..];
        if is_signature(c) {
            out.push(c);
        }
    }
    out
}

/// The logistic head that decides whether a reading replaces its line.
pub struct AcceptHead {
    pub weights: Vec<f64>,
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub threshold: f64,
}

/// One reading of a line by MathRec and by the plain recognizer.
#[derive(Clone, Debug)]
pub struct Reading {
    pub text: String,
    pub conf: f64,
    pub draft: String,
    pub draft_conf: f64,
}

/// The line's text when MathRec's reading replaces the plain one.
pub fn accept(r: &Reading, head: Option<&AcceptHead>, min_conf: f64, in_table: bool) -> Option<String> {
    let kept = match head {
        None => (r.conf >= min_conf).then(|| accept_math(&r.text, &r.draft)).flatten()?,
        Some(head) => {
            let parts: Vec<&str> = r.text.split('$').collect();
            if r.text.is_empty() || parts.iter().step_by(2).any(|p| has_command(p) || p.contains(['^', '_', '{', '}']))
            {
                return None;
            }
            let kept = accept_math(&r.text, &r.draft);
            let math: usize = parts.iter().skip(1).step_by(2).map(|p| pyext::len(p)).sum();
            let plain: usize = parts.iter().map(|p| pyext::len(p)).sum();
            let draft: Vec<char> = r.draft.nfkc().filter(|&c| is_signature(c)).collect();
            let agree = SequenceMatcher::new(&draft, &reading_signature(&r.text), false).ratio();
            let ok = f64::from(kept.is_some());
            let x = [
                r.conf,
                r.draft_conf,
                ok,
                math as f64 / plain.max(1) as f64,
                agree,
                (split_ws(&r.text).count() as f64).ln_1p(),
                ok * r.conf,
                f64::from(in_table),
            ];
            let terms = head.weights[1..].iter().zip(x).zip(&head.mean).zip(&head.scale);
            let z = head.weights[0] + terms.map(|(((w, v), m), s)| w * (v - m) / s).sum::<f64>();
            if 1.0 / (1.0 + (-z).exp()) < head.threshold {
                return None;
            }
            match kept {
                Some(kept) => kept,
                None if r.text.contains('$') => r.text.clone(),
                None => return None,
            }
        }
    };
    Some(splice_prose(&r.text, &r.draft, kept))
}

/// The features of a line for the gate that decides whether MathRec reads it.
pub fn gate_features(
    prob: f64,
    draft: &str,
    flagged: usize,
    max_prob: f64,
    candidates: usize,
    source: &str,
) -> [f64; 16] {
    let length = pyext::len(draft);
    let share = |f: &dyn Fn(char) -> bool| draft.chars().filter(|&c| f(c)).count() as f64 / length.max(1) as f64;
    [
        prob,
        (length as f64).ln_1p(),
        share(&is_digit),
        share(&is_alpha),
        share(&|c| "=+-*/<>^_∑∫√≤≥±×÷∂∞≈≠∈∀∃→←|".contains(c)),
        share(&|c| "$€£¥%".contains(c)),
        share(&|c| c == ' '),
        split_ws(draft).count() as f64,
        share(&|c| ('\u{370}'..'\u{400}').contains(&c)),
        f64::from(draft.contains('=')),
        share(&is_upper),
        (flagged as f64).ln_1p(),
        max_prob,
        (candidates as f64).ln_1p(),
        f64::from(source == "ocr"),
        f64::from(source == "text"),
    ]
}
