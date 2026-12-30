//! PDF pages: the text layer where it can be trusted, OCR elsewhere.

use std::collections::HashSet;
use std::path::Path;

use imgops::Gray;
use pdfium::{Document, Lib, Page as PdfPage};
use pyext::difflib::{SequenceMatcher, Tag};
use pyext::{category, is_alpha, is_space, median, strip};

use crate::agree::{readable, right_to_left, snippet};
use crate::formula::{self, FormulaReader};
use crate::layout::union;
use crate::lines::{Ink, crop_lines};
use crate::math_text::{Reading, latin_line};
use crate::ocr::{Gap, Ocr, Read, State};
use crate::page::{Lines, Page};
use crate::textlayer::{Distrust, Run, TextLayer, Turn, read_text_layer};
use crate::token::{Kind, Token, decode};
use crate::{Box5, Result};

const MAX_PAGE_PIXELS: f64 = 100e6;
/// Lines whose start is read from the page image to check a text layer, and
/// about how many characters of each.
const CHECK_LINES: usize = 6;
const CHECK_CHARS: usize = 24;
const GAP_CAP: f64 = 10.0;
const EASY_GAP: f64 = 0.25;
const SURE_CONF: f64 = 0.97;
const LAYER_GROUPS: [&str; 3] = ["world", "rtl", "cjk"];
const LAYER_WEIGHTS: [f64; 11] = [0.06462, 0.07808, -0.1493, 0.3135, 1.514, 1.05, 7.785, 2.993, 3.216, 5.219, 3.738];
const LAYER_BIAS: f64 = -9.334;
/// Nats by which a symbol must be likelier than the digit it replaces.
const SYMBOL_MARGIN: f64 = 2.0;
const NOT_THE_PAGE: &str = "text layer does not match the page";

/// Whether a text layer is its page's text, from the lines checked.
fn layer_matches(reads: &[Gap]) -> bool {
    let lines: Vec<(f64, &Gap)> = reads.iter().filter_map(|r| Some((r.gap?.min(GAP_CAP), r))).collect();
    if lines.is_empty() {
        return true;
    }
    let n = lines.len() as f64;
    let mut gaps: Vec<f64> = lines.iter().map(|l| l.0).collect();
    gaps.sort_by(f64::total_cmp);
    let kept = if gaps.len() > 2 { &gaps[..gaps.len() - 1] } else { &gaps[..] };
    let share = |f: &dyn Fn(&(f64, &Gap)) -> bool| lines.iter().filter(|l| f(l)).count() as f64 / n;
    let over = |t: f64| share(&|l| l.0 > t);
    let group = |name: &str| over(0.5) * lines.iter().filter(|l| l.1.group == name).count() as f64 / n;
    let x = [
        kept.iter().sum::<f64>() / kept.len() as f64,
        median(&gaps),
        over(0.5),
        over(1.0),
        over(2.0),
        over(4.0),
        lines.iter().map(|l| l.1.conf).sum::<f64>() / n,
        group(LAYER_GROUPS[0]),
        group(LAYER_GROUPS[1]),
        group(LAYER_GROUPS[2]),
        share(&|l| l.0 > 1.0 && l.1.conf >= SURE_CONF),
    ];
    LAYER_BIAS + LAYER_WEIGHTS.iter().zip(x).map(|(w, v)| w * v).sum::<f64>() <= 0.0
}

/// Symbol boxes on the row of a line.
fn on_row<'a>(symbols: &'a [[f32; 4]], b: &Box5) -> impl Iterator<Item = &'a [f32; 4]> {
    let (y0, y1) = (b[1], b[3]);
    symbols
        .iter()
        .filter(move |s| s[3].min(y1) - s[1].max(y0) > 0.5 * (s[3] - s[1]).min((y1 as f64 - y0 as f64) as f32))
}

/// Places of a line's digits that lie in a symbol box.
fn symbol_places(tokens: &[Token], b: &Box5, symbols: &[[f32; 4]]) -> Vec<usize> {
    let row: Vec<&[f32; 4]> = on_row(symbols, b).collect();
    let inside = |x: f64| row.iter().any(|s| (s[0] - 1.0) as f64 <= x && x <= (s[2] + 1.0) as f64);
    (0..tokens.len()).filter(|&p| matches!(tokens[p].kind, Kind::Char('0'..='9')) && inside(tokens[p].x)).collect()
}

/// Of the digits at `places` in a line, those that the recognizer read as a
/// symbol or a dash, and that character.
fn symbol_candidates(layer: &[char], read: &[char], places: &[usize]) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    for (tag, a, b) in SequenceMatcher::new(layer, read, false).opcodes() {
        if tag == Tag::Replace && a.len() == b.len() {
            out.extend(
                a.zip(b)
                    .map(|(p, j)| (p, read[j]))
                    .filter(|(p, c)| places.contains(p) && matches!(category(*c), "Sm" | "So" | "Sk" | "Sc" | "Pd")),
            );
        }
    }
    out
}

/// Whether more than half of a box lies inside one of the others.
fn is_covered(b: &Box5, others: &[Box5]) -> bool {
    let area = ((b[2] - b[0]) * (b[3] - b[1])).max(1e-6);
    others.iter().any(|o| {
        let w = (b[2].min(o[2]) - b[0].max(o[0])).max(0.0);
        let h = (b[3].min(o[3]) - b[1].max(o[1])).max(0.0);
        w * h / area > 0.5
    })
}

/// The tokens of each detected line, and the characters outside every line.
/// Each character goes to the smallest box that holds its centre; the parts of
/// different runs in a line are ordered by x.
fn assign_runs(runs: &[Run], boxes: &[Box5], k: f64) -> (Vec<Vec<Token>>, usize) {
    let ink = |r: &Run| r.chars.iter().filter(|c| !is_space(c.0)).count();
    if boxes.is_empty() {
        return (Vec::new(), runs.iter().map(ink).sum());
    }
    let area: Vec<f32> = boxes.iter().map(|b| (b[2] - b[0]) * (b[3] - b[1])).collect();
    let home = |x: f64, y: f64| {
        let mut best: Option<usize> = None;
        for (j, b) in boxes.iter().enumerate() {
            let inside = b[0] as f64 <= x && x <= b[2] as f64 && b[1] as f64 <= y && y <= b[3] as f64;
            if inside && best.is_none_or(|i| area[j] < area[i]) {
                best = Some(j);
            }
        }
        best
    };
    // per line, the tokens of each run in content order
    let mut parts: Vec<Vec<Vec<Token>>> = vec![Vec::new(); boxes.len()];
    let mut lost = 0;
    for run in runs {
        let seq = Some(run.seq);
        let mut line: Option<usize> = None;
        for &(c, b) in &run.chars {
            let x = if is_space(c) {
                let Some(last) = line.and_then(|j| parts[j].last()?.last()) else { continue };
                last.x
            } else {
                line = home((b[0] + b[2]) / 2.0 * k, (b[1] + b[3]) / 2.0 * k);
                if line.is_none() {
                    lost += 1;
                    continue;
                }
                (b[0] + b[2]) / 2.0 * k
            };
            let part = &mut parts[line.unwrap()];
            if part.last().is_none_or(|p| p[0].seq != seq) {
                part.push(Vec::new());
            }
            part.last_mut().unwrap().push(Token { kind: Kind::Char(c), x, seq });
        }
    }
    let lines = parts
        .into_iter()
        .map(|mut parts| {
            let rtl = right_to_left(parts.iter().flatten());
            let key = |p: &Vec<Token>| {
                let xs = p.iter().map(|t| t.x);
                if rtl { -xs.fold(f64::NEG_INFINITY, f64::max) } else { xs.fold(f64::INFINITY, f64::min) }
            };
            parts.sort_by(|a, b| key(a).total_cmp(&key(b)));
            let mut line: Vec<Token> = Vec::new();
            for part in parts {
                if let Some(last) = line.last() {
                    let space = Token { kind: Kind::Char(' '), x: last.x, seq: part[0].seq };
                    line.push(space);
                }
                line.extend(part);
            }
            line
        })
        .collect();
    (lines, lost)
}

fn render(page: &PdfPage, scale: f64) -> Result<Gray> {
    let (w, h, pixels) = page.render_gray(scale)?;
    Ok(Gray::from_vec(w, h, pixels))
}

/// Whether the text of a page can be used as it is: it is really text, it is
/// what the page shows, and it runs from left to right.
pub fn has_good_text(page: &PdfPage) -> Result<bool> {
    let check = render(page, 1.0)?;
    let layer = read_text_layer(page, &check, Turn::default())?;
    Ok(layer.distrust.is_none() && layer.stats.page_turn() == 0 && !layer.stats.is_vertical())
}

/// Reads PDF pages.
pub struct Converter<'a> {
    pub ocr: &'a Ocr,
    pub dpi: f64,
    /// never read the text layer
    pub force_ocr: bool,
    pub table_heads: bool,
    /// not in Indra: another reader of formulas
    pub formulas: Option<FormulaReader<'a>>,
}

/// The pages of one PDF file.
pub struct PdfFile<'a> {
    pub lib: &'a Lib,
    pub path: &'a Path,
    pub doc: &'a Document,
}

impl Converter<'_> {
    /// Pixels per point: the set resolution, less for very large pages.
    pub fn page_scale(&self, page: &PdfPage) -> f64 {
        let area = page.width() as f64 * page.height() as f64;
        (self.dpi / 72.0).min((MAX_PAGE_PIXELS / area.max(1.0)).sqrt())
    }

    /// Reads one page; a page that fails comes back empty, with the reason.
    pub fn page(&self, state: &mut State, file: &PdfFile, index: usize) -> Page {
        self.try_page(state, file, index).unwrap_or_else(|e| Page {
            markdown: Some(String::new()),
            source: "error",
            note: e.to_string(),
            ..Page::default()
        })
    }

    fn try_page(&self, state: &mut State, file: &PdfFile, index: usize) -> Result<Page> {
        let page = file.doc.page(index)?;
        if self.force_ocr {
            return self.read_image(state, &page, "mode=ocr", true);
        }
        // PDFium gives a character the box of its glyph only in a document that
        // was opened after the glyph was rendered: render, then open again
        let check = render(&page, 1.0)?;
        let fresh = file.lib.open(file.path, None)?;
        self.read_pdf_page(state, &fresh.page(index)?, &check)
    }

    fn read_image(&self, state: &mut State, page: &PdfPage, note: &str, turn: bool) -> Result<Page> {
        let gray = render(page, self.page_scale(page))?;
        let mut out = self.ocr.read_page(state, &gray, turn, self.table_heads, self.formulas)?;
        out.note = format!("{note}; {}", out.note);
        Ok(out)
    }

    fn read_pdf_page(&self, state: &mut State, page: &PdfPage, check: &Gray) -> Result<Page> {
        let mut layer = read_text_layer(page, check, Turn::default())?;
        let turn = layer.stats.page_turn();
        let rotation = page.rotation()?;
        let mut vertical = false;
        if turn > 0 {
            if (rotation + 90 * turn as i32) % 360 == 0 {
                // the page's own rotation alone turns the text: read it without
                page.set_rotation(0);
                let upright = render(page, 1.0)?;
                let mut layer = read_text_layer(page, &upright, Turn::default())?;
                if !layer.runs.is_empty() && layer.distrust.is_none() {
                    layer.how.turn = turn;
                    let read = self.read_layer(state, page, &mut layer, true, false)?;
                    if let Some(read) = read {
                        return Ok(read);
                    }
                }
                page.set_rotation(rotation);
            }
            layer = read_text_layer(page, &check.rot90(-(turn as i32)), Turn { turn, frame: turn })?;
        } else if layer.stats.is_vertical() {
            // columns become lines on the page turned counter-clockwise
            layer = read_text_layer(page, &check.rot90(1), Turn { turn: 0, frame: 3 })?;
            vertical = true;
        }
        let broken = layer.distrust == Some(Distrust::BrokenFontMap);
        let unreadable = !broken && !self.readable(&layer.runs);
        let mut note = layer.distrust.map(|d| d.to_string()).unwrap_or_default();
        if !layer.runs.is_empty() && (layer.distrust.is_none() || unreadable) {
            let check = layer.distrust.is_none() && !unreadable;
            if let Some(read) = self.read_layer(state, page, &mut layer, check, vertical)? {
                return Ok(read);
            }
            note = NOT_THE_PAGE.to_owned();
        }
        // a broken font map still tells that the page is upright
        let upright = broken && (layer.stats.rotated as f64) < 0.5 * layer.stats.chars as f64;
        self.read_image(state, page, &note, !upright)
    }

    fn readable(&self, runs: &[Run]) -> bool {
        readable(runs.iter().map(|r| r.text.as_str()), &self.ocr.vocabs())
    }

    /// The page from its text layer, or `None` when `check` finds that the
    /// layer is not what the page shows.
    fn read_layer(
        &self,
        state: &mut State,
        page: &PdfPage,
        layer: &mut TextLayer,
        check: bool,
        vertical: bool,
    ) -> Result<Option<Page>> {
        let k = self.page_scale(page);
        let gray = render(page, k)?.rot90(-(layer.how.frame as i32));
        let boxes = self.ocr.detect(&gray)?.boxes;
        let (mut tokens, lost) = assign_runs(&layer.runs, &boxes, k);
        // a line that holds a run of bad codes is read from the image
        let mut repair: HashSet<usize> = HashSet::new();
        if !layer.rejected.is_empty() {
            let (bad, _) = assign_runs(&layer.rejected, &boxes, k);
            repair = (0..bad.len()).filter(|&i| !bad[i].is_empty()).collect();
            if !repair.is_empty() && !self.readable(&layer.runs) {
                return Ok(None);
            }
        }
        if !layer.symbols.is_empty() && !vertical {
            let symbols: Vec<[f32; 4]> = layer.symbols.iter().map(|b| b.map(|v| v * k as f32)).collect();
            self.fix_symbols(state, &gray, &boxes, &mut tokens, &symbols, &repair)?;
        }
        let mut read: Vec<Option<Read>> = tokens
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let text = if repair.contains(&i) { String::new() } else { decode(t, self.ocr.vocab(), false) };
                (!text.is_empty()).then(|| Read { text, conf: 1.0, tokens: t.clone() })
            })
            .collect();
        if check && !vertical && !self.layer_is_page(&gray, &boxes, &tokens, &read, layer.stats.bad_runs > 0)? {
            return Ok(None);
        }
        let mut source = "text";
        // sideways runs become lines of their own
        let side: Vec<&Run> = layer.rotated.iter().filter(|r| !strip(&r.text).is_empty()).collect();
        let side_boxes: Vec<Box5> = side
            .iter()
            .map(|r| {
                let [x0, y0, x1, y1] = r.bbox.map(|v| (v * k) as f32);
                [x0, y0, x1, y1, 1.0]
            })
            .collect();
        let empty: Vec<usize> = (0..read.len())
            .filter(|&i| read[i].is_none() && (repair.contains(&i) || !is_covered(&boxes[i], &side_boxes)))
            .collect();
        if !empty.is_empty() && self.readable(&layer.runs) {
            let targets: Vec<Box5> = empty.iter().map(|&i| boxes[i]).collect();
            for (&i, r) in empty.iter().zip(self.ocr.recognize(state, &gray, &targets, vertical)?) {
                if !strip(&r.text).is_empty() {
                    read[i] = Some(r);
                    source = "hybrid";
                }
            }
        }
        self.read_math(state, &gray, &boxes, &mut read, source)?;
        let (mut kept, mut lines): (Vec<Box5>, Vec<Read>) =
            boxes.iter().zip(read).filter_map(|(b, r)| Some((*b, r?))).unzip();
        if let Some(formulas) = self.formulas.filter(|_| !vertical && formula::expected(&lines, state)) {
            formula::place(formulas(&gray), state, self.ocr.vocab(), &kept, &mut lines);
        }
        for (r, b) in side.iter().zip(&side_boxes) {
            let x = (b[0] + b[2]) as f64 / 2.0; // one x: a sideways line is never cut
            kept.push(*b);
            lines.push(Read {
                text: r.text.clone(),
                conf: 1.0,
                tokens: r.text.chars().map(|c| Token { kind: Kind::Char(c), x, seq: Some(r.seq) }).collect(),
            });
        }
        let how = Lines { gray: Some(&gray), vertical, from_layer: true, table_heads: self.table_heads };
        let mut out = self.ocr.assemble(state, (gray.w, gray.h), kept, lines, how)?;
        out.source = source;
        out.rotation = 90 * layer.how.turn as i32;
        if vertical {
            out.turn_back(gray.h);
        }
        if lost > 0 {
            out.note += &format!("; {lost} chars outside detected lines");
        }
        Ok(Some(out))
    }

    /// Reads the start of a few lines from the image: the line halfway down
    /// first, the others when it does not clearly match.
    fn layer_is_page(
        &self,
        gray: &Gray,
        boxes: &[Box5],
        tokens: &[Vec<Token>],
        read: &[Option<Read>],
        dropped_runs: bool,
    ) -> Result<bool> {
        let letters = |r: &Read| r.text.chars().filter(|&c| is_alpha(c)).count();
        let full: Vec<usize> = (0..read.len()).filter(|&i| read[i].as_ref().is_some_and(|r| letters(r) >= 4)).collect();
        let mut picked: Vec<usize> =
            full.iter().copied().step_by((full.len() / CHECK_LINES).max(1)).take(CHECK_LINES).collect();
        if picked.is_empty() {
            return Ok(true);
        }
        let first = picked.remove(picked.len() / 2);
        let mut gaps = self.layer_gaps(gray, boxes, tokens, &[first])?;
        if !dropped_runs && gaps.iter().all(|g| g.gap.is_none_or(|g| g <= EASY_GAP)) {
            return Ok(true);
        }
        gaps.extend(self.layer_gaps(gray, boxes, tokens, &picked)?);
        Ok(layer_matches(&gaps))
    }

    fn layer_gaps(&self, gray: &Gray, boxes: &[Box5], tokens: &[Vec<Token>], lines: &[usize]) -> Result<Vec<Gap>> {
        let (starts, targets): (Vec<Vec<Token>>, Vec<Box5>) = lines
            .iter()
            .map(|&i| {
                let (start, cut) = snippet(&tokens[i], CHECK_CHARS);
                let mut b = boxes[i];
                if let Some(cut) = cut {
                    b[2] = b[2].min(cut as f32);
                }
                (start, b)
            })
            .unzip();
        self.ocr.layer_gaps(gray, &targets, &starts)
    }

    /// Puts the symbol in place of a layer digit where the recognizer finds it
    /// likelier.
    fn fix_symbols(
        &self,
        state: &mut State,
        gray: &Gray,
        boxes: &[Box5],
        tokens: &mut [Vec<Token>],
        symbols: &[[f32; 4]],
        skip: &HashSet<usize>,
    ) -> Result<()> {
        let mut lines: Vec<(usize, Vec<usize>, Box5)> = Vec::new();
        for (i, t) in tokens.iter().enumerate().filter(|(i, _)| !skip.contains(i)) {
            let places = symbol_places(t, &boxes[i], symbols);
            if places.is_empty() {
                continue;
            }
            // the box must hold the whole of every checked glyph
            let mut b = boxes[i];
            let xs: Vec<f32> = places.iter().map(|&p| t[p].x as f32).collect();
            let near: Vec<Box5> = on_row(symbols, &boxes[i])
                .filter(|s| xs.iter().any(|&x| s[0] - 1.0 <= x && x <= s[2] + 1.0))
                .map(|s| [s[0], s[1], s[2], s[3], 0.0])
                .collect();
            if !near.is_empty() {
                let around = union(near.iter());
                let pad = 0.3 * (b[3] as f64 - b[1] as f64);
                b[0] = b[0].min((around[0] as f64 - pad) as f32);
                b[2] = b[2].max((around[2] as f64 + pad) as f32);
            }
            let limit = (gray.w - 1) as f32;
            (b[0], b[2]) = (b[0].clamp(0.0, limit), b[2].clamp(0.0, limit));
            lines.push((i, places, b));
        }
        if lines.is_empty() {
            return Ok(());
        }
        let targets: Vec<Box5> = lines.iter().map(|l| l.2).collect();
        let reads = self.ocr.recognize(state, gray, &targets, false)?;
        let mut owners = Vec::new();
        let (mut pair_boxes, mut pair_tokens) = (Vec::new(), Vec::new());
        for ((i, places, b), r) in lines.iter().zip(reads) {
            let layer: Vec<char> = tokens[*i].iter().map(|t| t.char().unwrap_or(' ')).collect();
            let length = layer.iter().filter(|&&c| c != ' ').count();
            for (p, c) in symbol_candidates(&layer, &r.text.chars().collect::<Vec<_>>(), places) {
                let mut other = tokens[*i].clone();
                other[p].kind = Kind::Char(c);
                pair_boxes.extend([*b, *b]);
                pair_tokens.extend([tokens[*i].clone(), other]);
                owners.push((*i, p, c, length));
            }
        }
        let gaps = self.ocr.layer_gaps(gray, &pair_boxes, &pair_tokens)?;
        for (&(i, p, c, length), pair) in owners.iter().zip(gaps.as_chunks::<2>().0) {
            if let (Some(digit), Some(symbol)) = (pair[0].gap, pair[1].gap)
                && (digit - symbol) * length.max(1) as f64 >= SYMBOL_MARGIN
            {
                tokens[i][p].kind = Kind::Char(c);
            }
        }
        Ok(())
    }

    /// Text-layer lines that hold math, read by MathRec: the layer has the
    /// symbols but not the LaTeX.
    fn read_math(
        &self,
        state: &mut State,
        gray: &Gray,
        boxes: &[Box5],
        read: &mut [Option<Read>],
        source: &str,
    ) -> Result<()> {
        let Some(math) = &self.ocr.math else { return Ok(()) };
        let from_layer = |r: &Read| r.tokens.first().is_some_and(|t| t.seq.is_some()) && latin_line(&r.text);
        let lines: Vec<usize> = (0..read.len()).filter(|&i| read[i].as_ref().is_some_and(from_layer)).collect();
        let text = |i: usize| read[i].as_ref().map_or("", |r| r.text.as_str());
        let targets: Vec<Box5> = lines.iter().map(|&i| boxes[i]).collect();
        let crops = crop_lines(gray, &targets, self.ocr.line_height(), 1, None, self.ocr.threads);
        let drafts: Vec<&str> = lines.iter().map(|&i| text(i)).collect();
        let picked: Vec<usize> =
            math.select(&crops.iter().collect::<Vec<&Ink>>(), &drafts, source)?.into_iter().map(|c| lines[c]).collect();
        let targets: Vec<Box5> = picked.iter().map(|&i| boxes[i]).collect();
        for (&i, (text, conf)) in picked.iter().zip(math.read(gray, &targets, self.ocr.threads)?) {
            let Some(plain) = read[i].take() else { continue };
            let reading = Reading { text, conf, draft: plain.text.clone(), draft_conf: 1.0 };
            let Some(merged) = math.accept(&reading, false) else {
                read[i] = Some(plain);
                continue;
            };
            let first = plain.tokens.iter().filter_map(|t| t.seq).min();
            let x = (boxes[i][0] + boxes[i][2]) as f64 / 2.0;
            read[i] =
                Some(Read { text: merged.clone(), conf: 1.0, tokens: vec![Token::text(merged.clone(), x, first)] });
            state.accepted.insert(merged, (plain, reading));
        }
        Ok(())
    }
}
