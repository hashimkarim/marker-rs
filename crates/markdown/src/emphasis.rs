//! `*` and `_`: `GFMItalicAndBoldProcessor`.

use std::collections::HashMap;

use pyext::{is_alnum, is_space};

use crate::html::crosses_span;
use crate::pattern::re;

re!(fast RUNS = r"\*+|_+");

/// A run of one of the two characters.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Run {
    start: usize,
    end: usize,
}

impl Run {
    fn len(self) -> usize {
        self.end - self.start
    }
}

/// A run and whether it can open and close emphasis.
#[derive(Clone, Copy)]
struct Flanked {
    run: Run,
    opens: bool,
    closes: bool,
}

fn flank(text: &str, run: Run) -> Flanked {
    let is_word = |c: char| is_alnum(c) || c == '_';
    let is_mark = |c: char| !is_space(c) && !is_word(c);
    let before = text[..run.start].chars().next_back();
    let after = text[run.end..].chars().next();
    let opens = after.is_some_and(|c| !is_space(c) && (is_word(c) || before.is_none_or(|b| !is_word(b))));
    let closes =
        before.is_some_and(|c| !is_space(c) && (is_word(c) || after.is_none_or(|a| is_space(a) || is_mark(a))));
    Flanked { run, opens, closes }
}

/// The runs of one character while text is read. Runs of the same character
/// differ in length only, so that lengths can stand for them.
#[derive(Default)]
struct Pending {
    opens: Vec<Run>,
    /// Openings that were skipped or used in part, with the length used.
    unused_opens: HashMap<Run, usize>,
    unused_closes: Vec<Run>,
}

impl Pending {
    /// The length of an opening run that is left; counts the run as used.
    fn take(&mut self, open: Run) -> (usize, usize) {
        let offset = self.unused_opens.remove(&open).unwrap_or(0);
        (offset, open.len().saturating_sub(offset))
    }
}

pub fn emphasize(text: &str) -> Option<String> {
    let is_common = |c: &str| text.matches(c).count() > 1;
    if !is_common("*") && !is_common("_") {
        return None;
    }
    let mut text = text.to_owned();
    loop {
        let (new, is_nested) = pass(&text);
        let is_same = new == text;
        text = new;
        if !is_nested || is_same {
            return Some(text);
        }
    }
}

/// Handles the runs from left to right. Returns whether another pass is
/// needed for emphasis around what this one found.
fn pass(text: &str) -> (String, bool) {
    let runs = RUNS.find_iter(text).map(|m| flank(text, Run { start: m.start(), end: m.end() }));
    let runs: Vec<Flanked> = runs.filter(|f| f.opens || f.closes).collect();
    let crosses = |open: Run, close: Run| crosses_span(&text[open.end..close.start]);
    let mut pending = [Pending::default(), Pending::default()];
    let (mut out, mut at, mut is_nested) = (String::new(), 0, false);
    for (i, &Flanked { run, opens, closes }) in runs.iter().enumerate() {
        let kind = &mut pending[usize::from(text.as_bytes()[run.start] == b'_')];
        if closes {
            while kind.opens.last().is_some_and(|open| crosses(*open, run)) {
                kind.opens.pop();
            }
        }
        let open = if closes { kind.opens.pop() } else { None };
        let Some(mut open) = open else {
            if opens {
                kind.opens.push(run);
            }
            continue;
        };
        if open.start < at {
            is_nested = true;
            continue;
        }
        let (mut offset, mut left) = kind.take(open);
        let mut middle = None;
        if left != run.len() {
            if let Some((outer, inner)) = find_middle(kind, open, run, &crosses) {
                middle = inner;
                if outer != open {
                    open = outer;
                    (offset, left) = kind.take(open);
                }
            } else if !closes_now(text, open.len(), run, &runs, i) {
                kind.unused_opens.insert(open, offset);
                kind.opens.push(open);
                if opens {
                    kind.unused_opens.insert(run, 0);
                    kind.opens.push(run);
                } else {
                    kind.unused_closes.push(run);
                }
                continue;
            }
        }
        out.push_str(text.get(at..open.start + offset).unwrap_or(""));
        let used = write_span(&mut out, text, open, if left == 0 { open.len() } else { left }, run, middle);
        if used < run.len() {
            kind.unused_opens.insert(run, used);
            kind.opens.push(run);
        } else if used < left && kind.opens.last().is_some_and(|previous| previous.len() >= left - used) {
            is_nested = true;
        }
        // More than the whole run counts as text that follows it.
        let beyond = text[run.end..].char_indices().nth(used.saturating_sub(run.len()));
        at = if used <= run.len() { run.start + used } else { beyond.map_or(text.len(), |(i, _)| run.end + i) };
    }
    out.push_str(text.get(at..).unwrap_or(""));
    (out, is_nested)
}

/// Looks for a run between two that differ in length: gives the opening run,
/// which may be an earlier one, and the run in the middle, if any. This and
/// [`closes_now`] take the whole length of `open`, also if a part was used.
fn find_middle(
    kind: &mut Pending,
    open: Run,
    close: Run,
    crosses: &impl Fn(Run, Run) -> bool,
) -> Option<(Run, Option<Run>)> {
    let left = open.len();
    if left < close.len() && !kind.opens.is_empty() {
        if crosses(*kind.opens.last()?, open) {
            return None;
        }
        let outer = kind.opens.pop()?;
        let (_, left) = kind.take(outer);
        Some((outer, (left != close.len()).then_some(open)))
    } else if left > close.len() && !kind.unused_closes.is_empty() {
        let inside = |run: &&Run| open.end < run.start && run.start < close.start;
        Some((open, kind.unused_closes.iter().find(inside).copied()))
    } else {
        None
    }
}

/// Whether to close emphasis at a run that differs in length from the one
/// that opens it, rather than wait for a better one.
fn closes_now(text: &str, open: usize, run: Run, runs: &[Flanked], i: usize) -> bool {
    let Some(next) = runs.get(i + 1) else { return true };
    let close = run.len();
    let is_other = text.as_bytes()[next.run.start] != text.as_bytes()[run.start];
    if open < close && close >= 3 || is_other {
        return true;
    }
    let Flanked { opens, closes, .. } = runs[i];
    open < close && opens && (!next.closes || next.run.len() < open + close) && !next.opens
        || open > close && closes && !next.opens && !next.closes
}

/// Writes emphasised text with its tags; returns how much of the closing run
/// it used.
fn write_span(out: &mut String, text: &str, open: Run, open_len: usize, close: Run, middle: Option<Run>) -> usize {
    let close_len = close.len();
    let outer = open_len.min(close_len);
    let inner = middle.map_or(0, |m| open_len.max(close_len).min(m.len()));
    let syntax = &text[open.end - open_len..open.end];
    out.push_str(&syntax[..open_len.saturating_sub(outer + inner)]);
    out.push_str(&"<em>".repeat(outer % 2));
    out.push_str(&"<strong>".repeat(outer / 2));
    if let Some(middle) = middle {
        let tag = if middle.len() == 2 { "strong" } else { "em" };
        let is_left = open_len > close_len;
        if is_left {
            *out += &format!("<{tag}>");
        }
        out.push_str(text.get(open.end..middle.start).unwrap_or(""));
        *out += &if is_left { format!("</{tag}>") } else { format!("<{tag}>") };
        out.push_str(text.get(middle.end..close.start).unwrap_or(""));
        if open_len < close_len {
            *out += &format!("</{tag}>");
        }
    } else {
        out.push_str(&text[open.end..close.start]);
    }
    out.push_str(&"</strong>".repeat(outer / 2));
    out.push_str(&"</em>".repeat(outer % 2));
    outer + if open_len < close_len { inner } else { 0 }
}
