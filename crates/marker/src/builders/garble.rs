//! Tells text from the wrong characters that a broken font map gives.

use pyext::{is_alpha, split_ws, strip};

use crate::regex;

/// How garbled a text is, from 0 to 1; 0.5 and above is bad.
pub fn score_text_garble(text: &str) -> f64 {
    // Digit and capitals in a word: "4HE", "7HAT".
    regex!(SHIFTED, r"\b[0-9][A-Z]{2,}\b");
    // "diFFerent"
    regex!(LIGATURE, "[a-z][A-Z]{2,}[a-z]");
    // "Z First item"
    regex!(BULLET, r"(?:^|\n)Z [A-Z]");
    regex!(
        PUNCTUATION,
        r#"[A-Za-z][;:`\x7e^<>|&\\"()«»•!][A-Za-z]|(?:[A-Za-z][0-9]){2,}[A-Za-z]|[A-Za-z][0-9][a-z]{3,}"#
    );
    regex!(CONSONANTS, "(?i)[bcdfghjklmnpqrstvwxz]{5,}");
    regex!(MOJIBAKE, r"Ã[\x{80}-\x{bf}]|Â[\x{80}-\x{bf}]|â€");
    if strip(text).is_empty() {
        return 1.0;
    }
    if text.contains(|c| matches!(c, '\x01'..='\x08' | '\x0b' | '\x0e'..='\x1f')) {
        return 1.0;
    }
    let private = text.chars().filter(|c| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fffd}')).count();
    let private = private as f64 / pyext::len(text) as f64;
    if private >= 0.025 || [&SHIFTED, &LIGATURE, &BULLET].iter().any(|r| r.find_iter(text).nth(1).is_some()) {
        return 1.0;
    }
    let words: Vec<&str> = split_ws(text).filter(|w| w.contains(is_alpha)).collect();
    let mut bad = 0.0;
    if words.len() >= 6 {
        let is_bad = |w: &&&str| PUNCTUATION.is_match(w) || CONSONANTS.is_match(w) || MOJIBAKE.is_match(w);
        bad = words.iter().filter(is_bad).count() as f64 / words.len() as f64;
        if bad >= 0.10 {
            return (bad * 5.0).min(1.0);
        }
    }
    (private * 20.0).max(bad * 5.0).min(0.49)
}

/// Whether much of a text is in another script than Latin and Greek.
pub fn has_non_latin_script(text: &str) -> bool {
    let (mut letters, mut others, mut cjk) = (0, 0, 0);
    for c in text.chars().filter(|&c| is_alpha(c)) {
        letters += 1;
        if c > '\u{24f}' && !matches!(c, '\u{370}'..='\u{3ff}') {
            others += 1;
            cjk += usize::from(matches!(c, '\u{3040}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'));
        }
    }
    cjk >= 8 || letters >= 10 && others as f64 / letters as f64 >= 0.10
}
