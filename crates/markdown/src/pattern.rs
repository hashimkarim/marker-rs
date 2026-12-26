//! Regular expressions that mean what they do in Python's `re`.

use fancy_regex::Captures;

/// `\s` and `\w` as Python defines them, also inside a class.
fn python(pattern: &str) -> String {
    pattern.replace(r"\S", r"[^\s]").replace(r"\s", r"[\s\x1c-\x1f]").replace(r"\w", r"[\p{L}\p{N}_]")
}

pub fn fast(pattern: &str) -> regex::Regex {
    regex::Regex::new(&python(pattern)).expect("the pattern is valid")
}

pub fn fancy(pattern: &str) -> fancy_regex::Regex {
    let mut builder = fancy_regex::RegexBuilder::new(&python(pattern));
    builder.backtrack_limit(usize::MAX).build().expect("the pattern is valid")
}

/// A lazily compiled expression; `fancy` ones have back-references or look
/// around, the others run in linear time.
macro_rules! re {
    ($kind:ident $name:ident = $pattern:expr) => {
static $name: std::sync::LazyLock<re!(@$kind)> = std::sync::LazyLock::new(|| $crate::pattern::$kind(&$pattern));
    };
    (@fast) => {
        regex::Regex
    };
    (@fancy) => {
        fancy_regex::Regex
    };
}
pub(crate) use re;

/// `Regex.search(text, from)`
pub fn search<'t>(re: &fancy_regex::Regex, text: &'t str, from: usize) -> Option<Captures<'t>> {
    re.captures_from_pos(text, from).expect("there is no limit to backtracking")
}

/// `Regex.sub(new, text)`; the expression must not match nothing.
pub fn sub(re: &fancy_regex::Regex, text: &str, mut new: impl FnMut(&Captures) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = search(re, text, at) {
        let whole = found.get(0).expect("a match has a range");
        out.push_str(&text[at..whole.start()]);
        out.push_str(&new(&found));
        at = whole.end();
    }
    out + &text[at..]
}
