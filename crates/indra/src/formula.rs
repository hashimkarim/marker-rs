//! Not in Indra: puts the LaTeX of formulas that another model has read in the
//! place of what the lines of a page hold there.

use std::sync::LazyLock;

use imgops::Gray;
use pyext::difflib::SequenceMatcher;
use regex::Regex;

use crate::Box5;
use crate::layout::is_cjk;
use crate::ocr::{Layout, Read, State};
use crate::token::{Kind, Token, decode, is_blank, splice};
use crate::vocab::Vocab;

/// Two readings of one formula have at least this much in common.
const SAME: f64 = 0.5;
/// A formula of fewer tokens than this is a symbol or two, or a number.
const MIN_TOKENS: usize = 8;

/// MathRec's formulas in a line of text.
static SPAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$[^$]+\$").unwrap());

/// A formula on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    /// in pixels of the page image
    pub bbox: [f32; 4],
    /// on lines of its own
    pub display: bool,
    /// nothing for an inline formula that was found but not read
    pub latex: Option<String>,
}

/// Finds and reads the formulas of a page image.
pub type FormulaReader<'a> = &'a (dyn Fn(&Gray) -> Vec<Formula> + Sync);

/// The characters that the recognizer read, before MathRec did, without
/// numbers of its vocabulary.
fn characters(line: &Read, state: &State, vocab: &Vocab) -> Vec<Token> {
    let line = state.accepted.get(&line.text).map_or(line, |(plain, _)| plain);
    line.tokens.iter().map(|t| t.spelled(vocab)).collect()
}

/// Whether to look for formulas on a page, which takes long: MathRec has read
/// one.
pub fn expected(read: &[Read], state: &State) -> bool {
    let is_long = |text: &str| SPAN.find_iter(text).any(|m| m.as_str().split(' ').count() >= MIN_TOKENS);
    read.iter().any(|r| state.accepted.contains_key(&r.text) && is_long(&r.text))
}

/// Puts inline formulas into the lines of a page. The others wait for the
/// reading order, which goes by the lines as they were.
pub fn place(mut formulas: Vec<Formula>, state: &mut State, vocab: &Vocab, boxes: &[Box5], read: &mut [Read]) {
    // on a page without Chinese a formula with some is a misreading
    let is_chinese = |text: &str| text.contains(is_cjk);
    if !read.iter().any(|r| is_chinese(&r.text)) {
        formulas.iter_mut().for_each(|f| f.latex = f.latex.take().filter(|latex| !is_chinese(latex)));
    }
    let (display, inline): (Vec<Formula>, Vec<Formula>) = formulas.into_iter().partition(|f| f.display);
    let mut of_line: Vec<Vec<&Formula>> = vec![Vec::new(); read.len()];
    for formula in &inline {
        let [x0, y0, x1, y1] = formula.bbox;
        let y = (y0 + y1) / 2.0;
        let shared = |b: &Box5| if b[1] <= y && y <= b[3] { b[2].min(x1) - b[0].max(x0) } else { 0.0 };
        let best = (0..read.len()).max_by(|&i, &j| shared(&boxes[i]).total_cmp(&shared(&boxes[j])));
        if let Some(i) = best.filter(|&i| shared(&boxes[i]) >= 0.5 * (x1 - x0)) {
            of_line[i].push(formula);
        }
    }
    for (line, mut formulas) in read.iter_mut().zip(of_line) {
        if formulas.iter().any(|f| f.latex.is_some()) {
            formulas.sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
            place_inline(&formulas, state, vocab, line);
        }
    }
    state.display = display;
}

/// The lines of a page with their order and layout, while display formulas take
/// the place of some.
pub struct Ordered<'a> {
    pub boxes: &'a mut Vec<Box5>,
    pub read: &'a mut Vec<Read>,
    pub order: &'a mut Vec<usize>,
    pub layout: Option<&'a mut Layout>,
}

impl Ordered<'_> {
    /// Takes what a formula covers out of the lines, and puts a line and block
    /// of its own there.
    pub fn place(&mut self, formula: &Formula, state: &State, vocab: &Vocab) {
        let Some(latex) = &formula.latex else { return };
        let [x0, y0, x1, y1] = formula.bbox;
        let mut at = None;
        let mut covered = Vec::new();
        for (rank, &i) in self.order.iter().enumerate() {
            let b = &mut self.boxes[i];
            let height = b[3] - b[1];
            if b[3].min(y1) - b[1].max(y0) < 0.5 * height || b[2].min(x1) <= b[0].max(x0) {
                continue;
            }
            // what stands before or after it, such as its number, stays
            let slack = 0.25 * height;
            let tokens = characters(&self.read[i], state, vocab);
            let is_left = |t: &Token| t.x < f64::from(x0 - slack);
            let is_right = |t: &Token| t.x > f64::from(x1 + slack);
            let has = |side: &dyn Fn(&Token) -> bool| tokens.iter().any(|t| !is_blank(t, vocab) && side(t));
            let (left, right) = (has(&is_left), has(&is_right));
            if (left || right) && !has(&|t| !is_left(t) && !is_right(t)) {
                continue;
            }
            at = at.or(Some(rank + usize::from(left)));
            if !left && !right {
                covered.push(i);
                continue;
            }
            let rest: Vec<Token> = tokens.iter().filter(|t| is_left(t) || is_right(t)).cloned().collect();
            if !left {
                b[0] = x1.min(b[2]);
            } else if !right {
                b[2] = x0.max(b[0]);
            }
            self.read[i] = Read { text: decode(&rest, vocab, false), conf: self.read[i].conf, tokens: rest };
        }
        let at = at.unwrap_or_else(|| {
            // Indra found nothing there: after what stands above
            let above = |i: usize| {
                let b = &self.boxes[i];
                b[1] + b[3] < y0 + y1 && b[2].min(x1) > b[0].max(x0)
            };
            self.order.iter().rposition(|&i| above(i)).map_or(0, |rank| rank + 1)
        });
        let new = self.boxes.len();
        self.boxes.push([x0, y0, x1, y1, 0.0]);
        let text = format!("$${latex}$$");
        let token = Token { kind: Kind::Formula(text.clone(), Vec::new()), x: f64::from(x0 + x1) / 2.0, seq: None };
        self.read.push(Read { text, conf: 1.0, tokens: vec![token] });
        if let Some(layout) = &mut self.layout {
            layout.add_line(covered.first().copied());
        }
        self.order.insert(at, new);
        self.order.retain(|i| !covered.contains(i));
    }
}

/// Puts formulas, from left to right, into their line.
fn place_inline(formulas: &[&Formula], state: &mut State, vocab: &Vocab, line: &mut Read) {
    let Some(before) = state.accepted.get(&line.text).cloned() else {
        line.tokens = line.tokens.iter().map(|t| t.spelled(vocab)).collect();
        for formula in formulas {
            let [x0, _, x1, _] = formula.bbox.map(f64::from);
            let covers_text = line.tokens.iter().any(|t| x0 <= t.x && t.x <= x1 && !is_blank(t, vocab));
            if let Some(latex) = formula.latex.as_ref().filter(|_| covers_text) {
                line.tokens = splice(&line.tokens, x0, x1, &format!("${latex}$"));
            }
        }
        line.text = line.tokens.iter().map(Token::string).collect();
        return;
    };
    // MathRec's text has no places: a formula takes that of its own reading
    let mut spans: Vec<(std::ops::Range<usize>, Option<&str>)> =
        SPAN.find_iter(&line.text).map(|m| (m.range(), None)).collect();
    if spans.len() == formulas.len() {
        spans.iter_mut().zip(formulas).for_each(|(span, formula)| span.1 = formula.latex.as_deref());
    } else {
        for latex in formulas.iter().filter_map(|f| f.latex.as_deref()) {
            let letters = |text: &str| text.chars().filter(|&c| c != ' ' && c != '$').collect::<Vec<_>>();
            let alike = |range: &std::ops::Range<usize>| {
                SequenceMatcher::new(&letters(latex), &letters(&line.text[range.clone()]), false).ratio()
            };
            let free = spans.iter_mut().filter(|s| s.1.is_none()).map(|s| (alike(&s.0), s));
            if let Some((ratio, span)) = free.max_by(|a, b| a.0.total_cmp(&b.0))
                && ratio >= SAME
            {
                span.1 = Some(latex);
            }
        }
    }
    let mut text = String::new();
    let mut from = 0;
    for (range, latex) in spans {
        let Some(latex) = latex else { continue };
        text += &line.text[from..range.start];
        text += &format!("${latex}$");
        from = range.end;
    }
    text += &line.text[from..];
    let old = &line.tokens[0];
    line.tokens = vec![Token::text(text.clone(), old.x, old.seq)];
    line.text = text.clone();
    state.accepted.insert(text, before);
}
