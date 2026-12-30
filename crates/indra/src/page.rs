//! One page: turned upright, its lines read, cut and ordered, and put together
//! as layout blocks and markdown.

use std::sync::LazyLock;

use imgops::Gray;
use pyext::{is_alpha, mean, round_n, strip};
use regex::Regex;

use crate::formula::{self, FormulaReader, Ordered};
use crate::layout::{Block, Cells, block_markdown, page_blocks, round_box, split_blocks};
use crate::ocr::{Ocr, Read, State};
use crate::order::{GRID, TABLE, class_of, xycut_blocks};
use crate::rot_gate::read_rotated;
use crate::rtl::is_rtl;
use crate::session::{Input, Tensor};
use crate::skew::{MIN_TILT, estimate_skew, orient_input, preview, rotate, unrotate_box};
use crate::table_rel::read_table;
use crate::table_verify::{self, Tables};
use crate::token::{Kind, Token, decode, is_blank, unspliced};
use crate::vocab::Vocab;
use crate::{Box5, Result};

/// Gaps between characters, in line heights: a line is cut at a wider one, a
/// table line into cells, and a line at a column gutter.
const SPLIT_GAP: f64 = 3.0;
pub const CELL_GAP: f64 = 1.8;
const GUTTER_GAP: f64 = 1.6;
const GUTTER_EDGES: usize = 3;
const ORIENT_MIN: f32 = 0.95;
/// Orientation class of a page set in vertical columns.
const VERTICAL: usize = 4;
const SIDEWAYS_MASS: f64 = 0.8;
const SIDEWAYS_LINES: usize = 8;
const MARKER_GAP: f32 = 2.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub bbox: [f64; 4],
    pub text: String,
    pub conf: f64,
}

/// A page as read; boxes are pixels of the upright page.
#[derive(Clone, Debug, Default)]
pub struct Page {
    /// in reading order
    pub lines: Vec<Line>,
    pub blocks: Vec<Block>,
    pub markdown: Option<String>,
    /// ocr, text (text layer), hybrid or error
    pub source: &'static str,
    pub note: String,
    /// degrees counter-clockwise the input was turned
    pub rotation: i32,
    /// degrees of tilt undone after the turn
    pub skew: f64,
    pub vertical: bool,
}

/// How a page's lines came about.
#[derive(Clone, Copy, Default)]
pub struct Lines<'a> {
    /// the page the boxes are on, for tables and thumbnails
    pub gray: Option<&'a Gray>,
    /// a vertical page turned a quarter turn
    pub vertical: bool,
    pub from_layer: bool,
    /// tables from the order model's heads
    pub table_heads: bool,
}

fn line_height(b: &Box5) -> f64 {
    ((b[3] - b[1]) as f64).max(1.0)
}

/// One piece of a cut line.
pub struct Piece {
    pub b: Box5,
    pub text: String,
    pub tokens: Vec<Token>,
}

/// Cuts a line where two neighbouring characters are more than `gap` line
/// heights apart, or on both sides of one of the `cuts`.
pub fn split_line(b: &Box5, tokens: &[Token], gap: f64, cuts: &[f64], vocab: &Vocab, rtl: bool) -> Vec<Piece> {
    let h = line_height(b);
    let mut starts = vec![0];
    let mut previous: Option<f64> = None;
    for (i, t) in tokens.iter().enumerate().filter(|(_, t)| !is_blank(t, vocab)) {
        if previous.is_some_and(|p| t.x - p > gap * h || cuts.iter().any(|&c| p < c && c < t.x)) {
            starts.push(i);
        }
        previous = Some(t.x);
    }
    if starts.len() == 1 {
        return vec![Piece { b: *b, text: decode(tokens, vocab, rtl), tokens: tokens.to_vec() }];
    }
    starts.push(tokens.len());
    let mut out = Vec::new();
    for w in starts.windows(2) {
        let part = &tokens[w[0]..w[1]];
        let text = decode(part, vocab, rtl);
        let xs = || part.iter().filter(|t| !is_blank(t, vocab)).map(|t| t.x);
        if strip(&text).is_empty() || xs().next().is_none() {
            continue;
        }
        let left = (xs().fold(f64::INFINITY, f64::min) - 0.35 * h) as f32;
        let right = (xs().fold(f64::NEG_INFINITY, f64::max) + 0.35 * h) as f32;
        out.push(Piece {
            b: [b[0].max(left), b[1], b[2].min(right), b[3], 0.0],
            text: strip(&text).to_owned(),
            tokens: part.to_vec(),
        });
    }
    out
}

/// Per line, the x of its gaps that sit on a column gutter: other lines end at
/// their left side or start at their right side.
fn gutter_cuts(boxes: &[Box5], read: &[Read], vocab: &Vocab) -> Vec<Vec<f64>> {
    let near = |i: usize, left: f64, right: f64, h: f64, exact: bool| {
        let others = boxes.iter().enumerate().filter(|(j, _)| *j != i);
        // numpy keeps 32 bits here, except for text-layer positions
        if exact {
            others
                .filter(|(_, b)| (b[2] as f64 - left).abs() < 0.5 * h || (b[0] as f64 - right).abs() < 0.5 * h)
                .count()
        } else {
            let reach = (0.5 * h) as f32;
            others.filter(|(_, b)| (b[2] - left as f32).abs() < reach || (b[0] - right as f32).abs() < reach).count()
        }
    };
    boxes
        .iter()
        .zip(read)
        .enumerate()
        .map(|(i, (b, r))| {
            let h = line_height(b);
            let tokens: Vec<&Token> = r.tokens.iter().filter(|t| !is_blank(t, vocab)).collect();
            tokens
                .windows(2)
                .filter(|w| {
                    let (a, c) = (w[0].x, w[1].x);
                    c - a > GUTTER_GAP * h && near(i, a + 0.35 * h, c - 0.35 * h, h, w[0].seq.is_some()) >= GUTTER_EDGES
                })
                .map(|w| (w[0].x + w[1].x) / 2.0)
                .collect()
        })
        .collect()
}

/// Drops lines of leader characters, and joins a lone list marker to the line
/// that starts after it.
fn tidy_lines(boxes: &mut Vec<Box5>, read: &mut Vec<Read>, rtl: bool, vocab: &Vocab) {
    static ENUMERATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:(\d{1,3}|[A-Za-z])[.)]|\((\d{1,3}|[A-Za-z]|[ivxlcIVXLC]{1,5})\))$").unwrap());
    const LEADERS: &str = ".·…‥_-–—=";
    const BULLETS: &str = "•◦▪▫●○■□‣⁃∙*";
    let heights: Vec<f32> = boxes.iter().map(|b| b[3] - b[1]).collect();
    let mut keep: Vec<bool> = read
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let core: Vec<char> = r.text.chars().filter(|&c| c != ' ').collect();
            let is_leader = !core.is_empty() && core.iter().all(|&c| LEADERS.contains(c));
            let wide = boxes[i][2] - boxes[i][0] >= 3.0 * heights[i];
            !(is_leader && (core.len() >= 3 || wide || !core.iter().any(|c| matches!(c, '-' | '–' | '—'))))
        })
        .collect();
    for i in 0..read.len() {
        let marker = strip(&read[i].text).to_owned();
        let is_bullet = pyext::len(&marker) == 1 && BULLETS.contains(&marker);
        if !keep[i] || !(is_bullet || ENUMERATOR.is_match(&marker)) {
            continue;
        }
        let mut best: Option<(usize, f32)> = None;
        for j in 0..read.len() {
            if j == i || !keep[j] || strip(&read[j].text).is_empty() {
                continue;
            }
            let (a, b) = (&boxes[i], &boxes[j]);
            if a[3].min(b[3]) - a[1].max(b[1]) < 0.5 * heights[i].min(heights[j]) {
                continue;
            }
            let gap = if rtl { a[0] - b[2] } else { b[0] - a[2] };
            if -0.3 * heights[i] <= gap
                && gap <= MARKER_GAP * heights[i].max(heights[j])
                && best.is_none_or(|(_, g)| gap < g)
            {
                best = Some((j, gap));
            }
        }
        let Some((j, _)) = best else { continue };
        let marks = std::mem::take(&mut read[i].tokens);
        let item = &mut read[j];
        if let (Some(last), Some(first)) = (marks.last(), item.tokens.first())
            && !rtl
            && last.is_id() == first.is_id()
        {
            let kind = if first.is_id() { vocab.space.map(Kind::Id) } else { Some(Kind::Char(' ')) };
            if let Some(kind) = kind {
                let x = (boxes[i][2] + boxes[j][0]) as f64 / 2.0;
                let space = Token { kind, x, seq: last.seq };
                item.tokens = marks.iter().cloned().chain([space]).chain(std::mem::take(&mut item.tokens)).collect();
            }
        }
        item.text = format!("{marker} {}", strip(&item.text));
        let (a, b) = (boxes[i], boxes[j]);
        boxes[j] = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3]), 0.0];
        keep[i] = false;
    }
    let mut kept = keep.iter();
    boxes.retain(|_| *kept.next().unwrap());
    let mut kept = keep.iter();
    read.retain(|_| *kept.next().unwrap());
}

/// A box mirrored left to right on a page `width` wide.
fn mirror(b: &Box5, width: f64) -> Box5 {
    [width as f32 - b[2], b[1], width as f32 - b[0], b[3], b[4]]
}

fn has_formula(r: &Read) -> bool {
    r.tokens.iter().any(Token::is_formula)
}

impl Ocr {
    /// The turn (a class of the orientation model) that the page needs.
    fn turn_of(&self, state: &mut State, gray: &Gray, small: &Gray, tilt: f64) -> Result<usize> {
        let Some(orient) = &self.orient else { return Ok(0) };
        let straight;
        let level = if tilt.abs() >= MIN_TILT {
            straight = rotate(small, tilt);
            &straight
        } else {
            small
        };
        let p = orient.run(&[("x", Input::F32(&orient_input(level)))])?.f32(0).data;
        let mut k = 0;
        for (i, &v) in p.iter().enumerate() {
            if v > p[k] {
                k = i;
            }
        }
        if p[k] <= ORIENT_MIN {
            let vertical = p.get(VERTICAL).copied();
            let sideways = p[1] + p[3] + vertical.unwrap_or(0.0);
            if sideways as f64 >= SIDEWAYS_MASS {
                let side = if vertical.is_some_and(|v| v > p[3]) { VERTICAL } else { 3 };
                return self.read_turn(state, gray, small, tilt, side);
            }
            return Ok(0);
        }
        if k == 2 {
            let conf = |state: &mut State, k: usize| -> Result<f64> {
                let (page, _) = self.turned(gray, small, k, tilt);
                let boxes = self.longest_lines(&page)?;
                self.mean_conf(state, &page, &boxes)
            };
            let up = conf(state, 0)?;
            return Ok(if conf(state, 2)? > up { 2 } else { 0 });
        }
        Ok(k)
    }

    fn longest_lines(&self, gray: &Gray) -> Result<Vec<Box5>> {
        let mut boxes = self.detect(gray)?.boxes;
        boxes.sort_by(|a, b| (b[2] - b[0]).total_cmp(&(a[2] - a[0])));
        boxes.truncate(SIDEWAYS_LINES);
        Ok(boxes)
    }

    fn mean_conf(&self, state: &mut State, gray: &Gray, boxes: &[Box5]) -> Result<f64> {
        let read = self.recognize(state, gray, boxes, false)?;
        Ok(if read.is_empty() { 0.0 } else { mean(&read.iter().map(|r| r.conf).collect::<Vec<_>>()) })
    }

    /// Reads a few lines of a page that may lie sideways as it stands and
    /// turned each way: the surest reading picks the turn.
    fn read_turn(&self, state: &mut State, gray: &Gray, small: &Gray, tilt: f64, side: usize) -> Result<usize> {
        let (up, _) = self.turned(gray, small, 0, tilt);
        let (left, _) = self.turned(gray, small, 3, tilt);
        let lines = self.longest_lines(&left)?;
        let (w, h) = (left.w as f32, left.h as f32);
        let turned: Vec<Box5> = lines.iter().map(|b| [w - b[2], h - b[3], w - b[0], h - b[1], b[4]]).collect();
        let up_lines = self.longest_lines(&up)?;
        let scores = [
            (0, self.mean_conf(state, &up, &up_lines)?),
            (1, self.mean_conf(state, &left.rot90(2), &turned)?),
            (side, self.mean_conf(state, &left, &lines)?),
        ];
        let best = scores.into_iter().reduce(|a, b| if b.1 > a.1 { b } else { a }).unwrap();
        Ok(if best.1 > 0.0 { best.0 } else { 0 })
    }

    /// The page turned upright from class `k` and straightened, and the tilt
    /// undone.
    fn turned(&self, gray: &Gray, small: &Gray, k: usize, tilt: f64) -> (Gray, f64) {
        let quarter = if k == VERTICAL { 1 } else { -(k as i32) };
        let gray = gray.rot90(quarter);
        // a half turn keeps the rows, a quarter turn does not
        let tilt =
            if matches!(k, 1 | 3 | VERTICAL) { estimate_skew(&small.rot90(quarter), self.threads) } else { tilt };
        if tilt.abs() >= MIN_TILT { (rotate(&gray, tilt), tilt) } else { (gray, 0.0) }
    }

    /// Reads a page image. `turn`: the page may lie sideways or upside down.
    pub fn read_page(
        &self,
        state: &mut State,
        gray: &Gray,
        turn: bool,
        table_heads: bool,
        formulas: Option<FormulaReader>,
    ) -> Result<Page> {
        let small = preview(gray);
        let tilt = estimate_skew(&small, self.threads);
        let k = if turn { self.turn_of(state, gray, &small, tilt)? } else { 0 };
        let (gray, skew) = self.turned(gray, &small, k, tilt);
        let mut found = self.detect(&gray)?;
        let vertical = k == VERTICAL;
        let mut read = self.recognize(state, &gray, &found.boxes, vertical)?;
        if self.rotated_lines && !vertical {
            read_rotated(self, state, &gray, &mut found, &mut read)?;
        }
        if let Some(formulas) = formulas.filter(|_| !vertical && formula::expected(&read, state)) {
            formula::place(formulas(&gray), state, self.vocab(), &found.boxes, &mut read);
        }
        let how = Lines { gray: Some(&gray), vertical, from_layer: false, table_heads };
        let mut page = self.assemble(state, (gray.w, gray.h), found.boxes, read, how)?;
        page.source = "ocr";
        page.rotation = if vertical { 0 } else { 90 * k as i32 };
        page.skew = round_n(skew, 2);
        if skew != 0.0 {
            page.map_boxes(|b| unrotate_box(b, skew, (gray.w, gray.h)));
        }
        if vertical {
            page.turn_back(gray.h);
        }
        Ok(page)
    }

    /// Lines cut at wide gaps, in reading order, as blocks and markdown.
    pub fn assemble(
        &self,
        state: &mut State,
        size: (usize, usize),
        boxes: Vec<Box5>,
        read: Vec<Read>,
        how: Lines,
    ) -> Result<Page> {
        let vocab = self.vocab();
        let letters = || read.iter().flat_map(|r| r.text.chars()).filter(|&c| is_alpha(c));
        let n_rtl = letters().filter(|&c| is_rtl(c)).count();
        let rtl = n_rtl > letters().count() - n_rtl;
        state.page_rtl = Some(rtl);
        let width = size.0 as f64;
        // reading order and markdown work on a right-to-left page mirrored
        let geo = |boxes: &[Box5]| -> Vec<Box5> {
            if rtl { boxes.iter().map(|b| mirror(b, width)).collect() } else { boxes.to_vec() }
        };

        let cuts = gutter_cuts(&boxes, &read, vocab);
        let (mut cut_boxes, mut cut_read) = (Vec::new(), Vec::new());
        for ((b, r), cuts) in boxes.iter().zip(&read).zip(&cuts) {
            for p in split_line(b, &r.tokens, SPLIT_GAP, cuts, vocab, rtl) {
                cut_boxes.push(p.b);
                cut_read.push(Read { text: p.text, conf: r.conf, tokens: p.tokens });
            }
        }
        let (mut boxes, mut read) = (cut_boxes, cut_read);
        tidy_lines(&mut boxes, &mut read, rtl, vocab);

        // the layout model reads a line with a spliced formula as it was
        let plain_texts = |read: &[Read]| -> Vec<String> {
            read.iter()
                .map(|r| if has_formula(r) { decode(&unspliced(&r.tokens), vocab, rtl) } else { r.text.clone() })
                .collect()
        };
        let order_lines = |boxes: &[Box5], read: &[Read]| {
            let page = (size.0 as f64, size.1 as f64);
            let image = how.gray.map(|g| (g, boxes));
            self.reading_order(&geo(boxes), &plain_texts(read), page, image, how.table_heads)
        };
        let (mut order, mut layout) = order_lines(&boxes, &read)?;
        let in_table = |class: &Tensor<f32>, i: usize| class_of(&[i], class) == TABLE;
        if let (Some(l), Some(math)) = (&layout, &self.math)
            && math.has_accept_head()
        {
            // the head sees only now which lines are in a table
            let mut changed = false;
            for (i, r) in read.iter_mut().enumerate() {
                if in_table(&l.class, i)
                    && let Some((plain, reading)) = state.accepted.get(&r.text)
                    && math.accept(reading, true).is_none()
                {
                    *r = plain.clone();
                    changed = true;
                }
            }
            if changed {
                (order, layout) = order_lines(&boxes, &read)?;
            }
        }
        if let Some(l) = layout.as_mut().filter(|_| how.vertical) {
            // the order model does not know vertical pages
            let n = boxes.len();
            let blocks = xycut_blocks(&boxes);
            l.same.data.fill(-1.0);
            for b in &blocks {
                for &i in b {
                    b.iter().for_each(|&j| l.same.data[i * n + j] = 1.0);
                }
            }
            for row in l.class.data.chunks_exact_mut(l.class.shape[1]) {
                GRID.iter().for_each(|&c| row[c] = -1e4);
            }
            l.table = None;
            order = blocks.into_iter().flatten().collect();
        } else if let Some(l) = layout.as_ref().filter(|l| l.table.is_some()) {
            // the table heads expect one line per cell
            let (mut cell_boxes, mut cell_read) = (Vec::new(), Vec::new());
            for (i, (b, r)) in boxes.iter().zip(&read).enumerate() {
                if !in_table(&l.class, i) {
                    cell_boxes.push(*b);
                    cell_read.push(r.clone());
                    continue;
                }
                for p in split_line(b, &r.tokens, CELL_GAP, &[], vocab, rtl) {
                    cell_boxes.push(p.b);
                    cell_read.push(Read { text: p.text, conf: r.conf, tokens: p.tokens });
                }
            }
            if cell_boxes.len() != boxes.len() {
                (boxes, read) = (cell_boxes, cell_read);
                (order, layout) = order_lines(&boxes, &read)?;
            }
        }

        for formula in std::mem::take(&mut state.display) {
            let (boxes, read, order) = (&mut boxes, &mut read, &mut order);
            Ordered { boxes, read, order, layout: layout.as_mut() }.place(&formula, state, vocab);
        }
        state.accepted.clear();

        let lines = order
            .iter()
            .map(|&i| Line {
                bbox: round_box([boxes[i][0], boxes[i][1], boxes[i][2], boxes[i][3]]),
                text: read[i].text.clone(),
                conf: round_n(read[i].conf, 4),
            })
            .collect();
        let texts: Vec<String> = read.iter().map(|r| r.text.clone()).collect();
        let mut page = Page {
            lines,
            note: if how.vertical { "order=xycut" } else { "order=model" }.to_owned(),
            ..Page::default()
        };
        let Some(mut layout) = layout else {
            page.markdown = (boxes.len() < 2).then(|| texts.join("\n"));
            return Ok(page);
        };
        let upright = geo(&boxes);
        let blocks = split_blocks(&order, &layout.same);
        let table_blocks: Vec<&Vec<usize>> = blocks.iter().filter(|b| class_of(b, &layout.class) == TABLE).collect();
        let mut tables = Tables::new();
        if let (Some(models), Some(gray), false) = (&self.tables, how.gray, how.vertical)
            && (models.for_layers || !how.from_layer)
        {
            for block in table_blocks.iter().filter(|b| b.len() >= 2) {
                let lines: Vec<(Box5, &[Token])> =
                    block.iter().map(|&i| (boxes[i], read[i].tokens.as_slice())).collect();
                if let Some(html) = read_table(models, gray, &lines, vocab, rtl)? {
                    tables.insert(block.to_vec(), html);
                }
            }
        }
        let cells_of = |i: usize, tokens: &[Token]| -> Cells {
            let pieces = split_line(&boxes[i], tokens, CELL_GAP, &[], vocab, rtl);
            pieces.into_iter().map(|p| (if rtl { mirror(&p.b, width) } else { p.b }, p.text)).collect()
        };
        let mut cells: Vec<Cells> = vec![Vec::new(); boxes.len()];
        for &i in table_blocks.into_iter().flatten() {
            cells[i] = cells_of(i, &read[i].tokens);
        }
        if let Some(verifier) = self.verifiers[usize::from(how.from_layer)].as_ref().filter(|_| !how.vertical) {
            let plain = plain_texts(&read);
            let mut plain_cells = cells.clone();
            for (i, r) in read.iter().enumerate().filter(|(i, _)| plain[*i] != texts[*i] && !cells[*i].is_empty()) {
                plain_cells[i] = cells_of(i, &unspliced(&r.tokens));
            }
            let view = table_verify::Page {
                boxes: &upright,
                texts: &plain,
                order: &order,
                cells: &plain_cells,
                gray: how.gray,
            };
            if let Some(class) = verifier.apply(&view, &layout, &mut tables) {
                layout.class = class;
            }
        }
        page.blocks = page_blocks(&upright, &texts, &order, &layout);
        if rtl {
            for b in &mut page.blocks {
                let [x0, y0, x1, y1] = b.bbox;
                b.bbox = round_box([(width - x1) as f32, y0 as f32, (width - x0) as f32, y1 as f32]);
            }
        }
        let parts: Vec<String> = blocks
            .iter()
            .map(|b| match tables.remove(b) {
                Some(html) => html,
                None => block_markdown(b, &upright, &texts, &layout, &cells),
            })
            .filter(|p| !p.is_empty())
            .collect();
        page.markdown = Some(parts.join("\n\n"));
        Ok(page)
    }
}

impl Page {
    pub fn map_boxes(&mut self, f: impl Fn([f64; 4]) -> [f64; 4]) {
        self.lines.iter_mut().for_each(|l| l.bbox = f(l.bbox));
        self.blocks.iter_mut().for_each(|b| b.bbox = f(b.bbox));
    }

    /// Boxes of a vertical page read turned, `height` pixels high, on the page
    /// as it is.
    pub fn turn_back(&mut self, height: usize) {
        let w = height as f64;
        self.map_boxes(|b| [w - b[3], b[0], w - b[1], b[2]]);
        self.vertical = true;
    }
}
