//! The figures of a scanned page, whose image is all there is.
//!
//! The text that was read from a drawing is mostly noise, and so is what the
//! layout makes of it. So the ink decides: a drawing is connected ink larger
//! than letters. A caption says which ink belongs to its figure; without one,
//! a large drawing is a figure if it is no frame and has few letters in it, as
//! a table would.

use std::collections::HashMap;

use imgops::{Gray, Image, connected_components, ink};

use crate::geometry::{Box4, area, common, gap, grow, height, hull, inside, touches, union, width};
use crate::{Figure, Line, Page, Role};

/// The least size of a drawing, in points: more than any letter or bracket.
const LONG: f64 = 40.0;
const SHORT: f64 = 20.0;
/// Darker than this is ink, also where all around it is dark.
const BLACK: u8 = 90;
/// Ink as long as this in a row or a column is a straight line, in points.
const STRAIGHT: f64 = 9.0;
/// The side of a cell in which ink is noted, in points.
const CELL: f64 = 4.0;
/// Parts of one figure are at most this share of the page's height apart.
const REACH: f64 = 0.09;
/// Parts that are this close belong together in any case, in points.
const CLOSE: f64 = 8.0;
/// The share of the page that the largest drawing of a figure without a
/// caption has at least.
const LEAST: f64 = 0.035;
/// The least share of its box, in fifths of its sides, that a drawing crosses.
const CROSSED: f64 = 0.5;
/// The share of a table that its letters cover at least.
const LETTERS: f64 = 0.05;
/// More of a drawing than this is letters only in noise and in print.
const PRINT: f64 = 0.17;
/// A drawing without a caption has fewer words in it than a form or a cover.
const WORDS: usize = 40;
/// Photos have more ink than rules, as a share of their box.
const DARK: f64 = 0.3;
const PHOTO: f64 = 0.15;
/// The share of the ink of rules and frames that is in no straight line.
const CURVED: f64 = 0.125;

/// What the image of a page shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ink {
    /// Connected ink larger than letters.
    drawings: Vec<Box4>,
    /// Smaller marks: letters, symbols, dashes.
    specks: Vec<Box4>,
    /// The cells with ink of a drawing.
    cells: Option<Image<bool>>,
    /// For each row of cells, the ink of drawings, and what of it is part of
    /// no straight line.
    strokes: Option<Image<[u32; 2]>>,
    /// The area of a pixel, in square points.
    pixel: f64,
}

impl Ink {
    fn read(image: &Gray, size: [f64; 2]) -> Self {
        let scale = [size[0] / image.w as f64, size[1] / image.h as f64];
        let mut mask = ink(image);
        mask.iter_mut().zip(&image.data).for_each(|(m, v)| *m |= *v < BLACK);
        let mask = Image::from_vec(image.w, image.h, mask);
        let (labels, found) = connected_components(&mask, true);
        let mut out = Ink { pixel: scale[0] * scale[1], ..Ink::default() };
        let mut is_drawing = vec![false; found.len() + 1];
        for (i, c) in found.iter().enumerate() {
            let (x, y) = (c.left as f64 * scale[0], c.top as f64 * scale[1]);
            let bbox = [x, y, x + c.width as f64 * scale[0], y + c.height as f64 * scale[1]];
            let (short, long) = (width(&bbox).min(height(&bbox)), width(&bbox).max(height(&bbox)));
            // The dark rim of the paper.
            let at_rim = bbox[0] < 3.0 || bbox[1] < 3.0 || bbox[2] > size[0] - 3.0 || bbox[3] > size[1] - 3.0;
            let fill = c.area as f64 / (c.width * c.height).max(1) as f64;
            if at_rim && (fill < 0.12 || short < 0.06 * size[0].min(size[1])) {
                continue;
            }
            if long >= LONG && short >= SHORT {
                is_drawing[i + 1] = true;
                out.drawings.push(bbox);
            } else if long >= 3.0 {
                out.specks.push(bbox);
            }
        }
        let count = |v: f64| (v / CELL).ceil().max(1.0) as usize;
        let mut cells = Image::new(count(size[0]) + 1, count(size[1]) + 1, false);
        let mut strokes = Image::new(cells.w, cells.h, [0; 2]);
        let is_ink = |x: usize, y: usize| is_drawing[labels.row(y)[x] as usize];
        let mut is_straight = Image::new(image.w, image.h, false);
        let run = (STRAIGHT / scale[0]).round().max(2.0) as usize;
        for y in 0..image.h {
            let mut start = 0;
            for x in 0..=image.w {
                if x == image.w || !is_ink(x, y) {
                    if x - start >= run {
                        is_straight.row_mut(y)[start..x].fill(true);
                    }
                    start = x + 1;
                }
            }
        }
        for x in 0..image.w {
            let mut start = 0;
            for y in 0..=image.h {
                if y == image.h || !is_ink(x, y) {
                    if y - start >= run {
                        (start..y).for_each(|y| is_straight.row_mut(y)[x] = true);
                    }
                    start = y + 1;
                }
            }
        }
        for y in 0..image.h {
            let row = cells.row_mut((y as f64 * scale[1] / CELL) as usize);
            for (x, label) in labels.row(y).iter().enumerate() {
                row[(x as f64 * scale[0] / CELL) as usize] |= is_drawing[*label as usize];
                if is_drawing[*label as usize] {
                    let cell = &mut strokes.row_mut((y as f64 * scale[1] / CELL) as usize)
                        [(x as f64 * scale[0] / CELL) as usize];
                    cell[0] += 1;
                    cell[1] += u32::from(!is_straight.row(y)[x]);
                }
            }
        }
        out.cells = Some(cells);
        out.strokes = Some(strokes);
        out
    }

    /// The share of the fifths of a box that a drawing crosses. A frame around
    /// a text has ink only at its sides.
    fn crossed(&self, b: &Box4) -> f64 {
        let Some(cells) = &self.cells else { return 0.0 };
        let has_ink = |x: usize, y: usize| {
            let at = |low: f64, high: f64, k: usize| ((low + (high - low) * k as f64 / 5.0) / CELL) as usize;
            (at(b[1], b[3], y)..at(b[1], b[3], y + 1).min(cells.h))
                .any(|r| cells.row(r)[at(b[0], b[2], x)..at(b[0], b[2], x + 1).min(cells.w)].contains(&true))
        };
        let inner = (1..4).flat_map(|y| (1..4).map(move |x| (x, y)));
        inner.filter(|(x, y)| has_ink(*x, *y)).count() as f64 / 9.0
    }

    /// The share of the ink of drawings that is in no straight line.
    fn curved(&self, b: &Box4) -> f64 {
        let Some(strokes) = &self.strokes else { return 0.0 };
        let at = |v: f64| (v / CELL) as usize;
        let mut sum = [0u32; 2];
        for y in at(b[1])..(at(b[3]) + 1).min(strokes.h) {
            for cell in &strokes.row(y)[at(b[0])..(at(b[2]) + 1).min(strokes.w)] {
                sum = [sum[0] + cell[0], sum[1] + cell[1]];
            }
        }
        f64::from(sum[1]) / f64::from(sum[0].max(1))
    }

    /// The share of a box that the ink of drawings covers.
    fn darkness(&self, b: &Box4) -> f64 {
        let Some(strokes) = &self.strokes else { return 0.0 };
        let at = |v: f64| (v / CELL) as usize;
        let rows = at(b[1])..(at(b[3]) + 1).min(strokes.h);
        let ink = rows.flat_map(|y| &strokes.row(y)[at(b[0])..(at(b[2]) + 1).min(strokes.w)]).map(|c| f64::from(c[0]));
        ink.sum::<f64>() * self.pixel / area(b).max(1.0)
    }

    /// The share of a box that letters cover.
    fn letters(&self, b: &Box4) -> f64 {
        let is_letter = |s: &&Box4| {
            let (short, long) = (width(s).min(height(s)), width(s).max(height(s)));
            (4.0..24.0).contains(&long) && short >= 1.5 && inside(s, b) > 0.9
        };
        self.specks.iter().filter(is_letter).map(area).sum::<f64>() / area(b).max(1.0)
    }
}

impl Ink {
    /// The rule between two columns may touch a drawing below the text. Cuts
    /// such a drawing off where the text ends.
    fn part_from_text(&mut self, lines: &[Line], is_prose: &[bool]) {
        let Some(cells) = &self.cells else { return };
        let hull_of = |b: &Box4| {
            // Not the rule itself, which is one cell wide.
            let at = |v: f64| (v / CELL) as usize;
            let rows = at(b[1])..(at(b[3]) + 1).min(cells.h);
            let filled = |y: usize| {
                let row = &cells.row(y)[at(b[0])..(at(b[2]) + 1).min(cells.w)];
                row.iter().filter(|c| **c).count() >= 5
            };
            let rows: Vec<usize> = rows.filter(|y| filled(*y)).collect();
            let (first, last) = (*rows.first()? as f64 * CELL, (*rows.last()? + 1) as f64 * CELL);
            Some([b[0], first.max(b[1]), b[2], last.min(b[3])])
        };
        for d in &mut self.drawings {
            let text = lines.iter().zip(is_prose).filter(|(l, p)| **p && l.role == Role::Body && l.long_words >= 4);
            let text: Vec<&Box4> = text.map(|l| &l.0.bbox).filter(|b| inside(b, d) > 0.8).collect();
            let Some(text) = hull(text.iter().copied()).filter(|_| text.len() >= 4) else { continue };
            let parts = [[d[0], text[3], d[2], d[3]], [d[0], d[1], d[2], text[1]]];
            let parts = parts.iter().filter(|p| height(p) >= SHORT).filter_map(hull_of);
            if let Some(part) = parts.max_by(|a, b| height(a).total_cmp(&height(b))) {
                *d = part;
            }
        }
    }

    /// Whether a drawing is made of rules with letters between them.
    fn is_ruled(&self, b: &Box4) -> bool {
        let (letters, curved) = (self.letters(b), self.curved(b));
        (letters > LETTERS && curved < CURVED || letters > 0.6 * LETTERS && curved < 0.3 * CURVED)
            && self.darkness(b) < DARK
    }

    /// A figure with all the ink in its zone that no other figure has.
    fn fill(&self, zone: &Box4, own: Option<Box4>, found: &[Option<Box4>], n: usize, lines: &[Line]) -> Option<Box4> {
        let is_free = |b: &Box4| {
            let has = |(i, f): (usize, &Option<Box4>)| i != n && f.is_some_and(|f| inside(b, &f) > 0.5);
            inside(b, zone) > 0.9 && !found.iter().enumerate().any(has)
        };
        let marks: Vec<&Box4> = self.drawings.iter().chain(&self.specks).filter(|b| is_free(b)).collect();
        // Letters that were read are no drawing.
        let drawn = marks.iter().filter(|m| !lines.iter().any(|l| inside(m, &l.bbox) > 0.5)).count();
        if own.is_none() && (drawn < 20 || 2 * drawn < marks.len()) {
            return None;
        }
        // Dust is alone.
        let is_dust =
            |m: &Box4| width(m).max(height(m)) < 12.0 && marks.iter().filter(|o| gap(o, m) < 10.0).count() < 4;
        hull(marks.iter().copied().filter(|m| !is_dust(m)).chain(own.as_ref()))
    }
}

impl Page {
    /// Notes what the image of a scanned page shows.
    pub fn read_scan(&mut self, image: &Gray) {
        self.marks.clear();
        self.ink = Some(Ink::read(image, self.size.map(|v| v / self.unit())));
    }

    /// What a point on a sheet of paper is on this page. Some scans say that
    /// they are a poster, with print as large as fits.
    fn unit(&self) -> f64 {
        (self.size[0].max(self.size[1]) / 842.0).max(1.0)
    }

    /// The lines of paragraphs: text with words, as dense as print is. What is
    /// read from a drawing is neither.
    fn prose(&self) -> Vec<bool> {
        // Words, area, rows and longest line of each block. A block may be one line here.
        let mut blocks: HashMap<usize, (usize, f64, f64, f64)> = HashMap::new();
        for line in &self.lines {
            let own = blocks.entry(line.block).or_default();
            let rows = (height(&line.bbox) / 13.0).round().max(1.0);
            *own = (own.0 + line.words, own.1 + area(&line.bbox), own.2 + rows, own.3.max(width(&line.bbox)));
        }
        let is_dense = |l: &Line| {
            let (words, area, rows, longest) = blocks[&l.block];
            // Notes in a drawing are narrower than a column.
            longest > 0.25 * self.size[0]
                && words >= 12
                && words as f64 >= 4.5 * rows
                && words as f64 * 330.0 > 0.35 * area
        };
        self.lines
            .iter()
            .map(|l| l.role == Role::Body && is_dense(l) || matches!(l.role, Role::Caption | Role::TableName))
            .collect()
    }

    /// Whether a large drawing beside a figure is another one, which has no
    /// caption that could be read: the caption is not below the middle of both.
    fn is_other_figure(&self, d: &Box4, f: &Box4, caption: &Box4, all: &[Box4], owners: &[Option<usize>]) -> bool {
        let is_large = |b: &Box4| area(b) >= LEAST * self.area();
        let is_level = |b: &Box4| common((b[1], b[3]), (f[1], f[3])) > 0.5 * height(b).min(height(f));
        if !is_large(d) || !is_large(f) || !is_level(d) || common((d[0], d[2]), (caption[0], caption[2])) > 0.0 {
            return false;
        }
        let beside = all.iter().zip(owners).filter(|(b, o)| o.is_none() && is_level(b)).map(|b| b.0);
        let row = beside.fold(*f, |a, b| union(&a, b));
        let middle = |b: &Box4| b[0].midpoint(b[2]);
        (middle(&row) - middle(caption)).abs() > 0.1 * width(&row)
    }

    /// The space between a caption and the text above it, as wide as its column.
    fn zone(&self, caption: &Box4, flow: &[Box4], tables: &[Box4], others: &[Box4]) -> Option<Box4> {
        let content = hull(self.lines.iter().map(|l| &l.bbox).chain(others))?;
        let headings = self.lines.iter().filter(|l| l.role == Role::Heading || self.is_header(l)).map(|l| &l.bbox);
        let ends: Vec<&Box4> = flow.iter().chain(headings).chain(tables).filter(|l| l[3] <= caption[1] + 3.0).collect();
        // A column of text beside it ends it at its sides.
        let mut out = [content[0], 0.0, content[2], caption[1]];
        let top = |b: &Box4| {
            let over = ends.iter().filter(|l| common((l[0], l[2]), (b[0], b[2])) > 0.0);
            over.map(|l| l[3]).fold(0.0, f64::max)
        };
        let least = caption[1] - top(caption);
        for l in ends.iter().chain(&flow.iter().collect::<Vec<_>>()) {
            if common((l[1], l[3]), (caption[1] - 0.7 * least, caption[1])) > 0.0 {
                if l[0] >= caption[2] {
                    out[2] = out[2].min(l[0]);
                } else if l[2] <= caption[0] {
                    out[0] = out[0].max(l[2]);
                }
            }
        }
        // Another figure or caption beside it has its own space.
        for o in others.iter().filter(|o| common((o[1], o[3]), (caption[1] - 0.7 * least, caption[3] + 12.0)) > 0.0) {
            if o[0] >= caption[2] {
                out[2] = out[2].min(o[0]);
            } else if o[2] <= caption[0] {
                out[0] = out[0].max(o[2]);
            }
        }
        out[1] = top(&out).max(if self.lines.iter().any(|l| self.is_header(l)) { 0.08 * self.size[1] } else { 0.0 });
        (height(&out) >= 60.0 && width(&out) >= 60.0).then_some(out)
    }

    fn is_header(&self, l: &Line) -> bool {
        l.bbox[3] < 0.1 * self.size[1] && (l.role == Role::Other || l.words >= 3)
    }

    /// Whether a drawing is the frame of a cover, with a title in it.
    fn is_cover(&self, b: &Box4) -> bool {
        let title = self.lines.iter().filter(|l| l.role == Role::Heading && inside(&l.bbox, b) > 0.8);
        area(b) > 0.3 * self.area() && title.map(|l| l.long_words).sum::<usize>() >= 3
    }

    pub(crate) fn scan_figures(mut self) -> Vec<Figure> {
        let mut ink = self.ink.take().unwrap_or_default();
        let unit = self.unit();
        self.size = self.size.map(|v| v / unit);
        self.lines.iter_mut().for_each(|l| l.bbox = l.bbox.map(|v| v / unit));
        let mut is_prose = self.prose();
        ink.part_from_text(&self.lines, &is_prose);
        // What was read over a drawing is no paragraph.
        for (line, is_prose) in self.lines.iter().zip(&mut is_prose) {
            let is_over = |d: &Box4| inside(&line.bbox, d) > 0.6 && ink.crossed(d) > CROSSED;
            *is_prose &= matches!(line.role, Role::Caption | Role::TableName) || !ink.drawings.iter().any(is_over);
        }
        let flow: Vec<Box4> = self.lines.iter().zip(&is_prose).filter(|l| *l.1).map(|l| l.0.bbox).collect();
        let adds_flow = |small: &[&Box4], large: &Box4| {
            flow.iter().any(|l| inside(l, large) > 0.3 && !small.iter().any(|s| inside(l, s) > 0.2))
        };
        // Brackets and fractions, and words in large print.
        let is_print = |d: &Box4| {
            let is_around =
                |l: &Line| matches!(l.role, Role::Table | Role::Body | Role::Heading) && inside(d, &l.bbox) > 0.8;
            area(d) < 0.015 * self.area() && self.lines.iter().any(is_around)
        };
        let mut drawings: Vec<Box4> = ink.drawings.iter().filter(|d| !is_print(d)).copied().collect();
        let is_large = |b: &Box4| area(b) >= LEAST * self.area();
        // Joins what is near, the nearest first. Large drawings stay apart if told
        // so, also when small ones lie between them.
        let join = |parts: &[Box4], reach: f64, keeps_large: bool| {
            let mut out = parts.to_vec();
            loop {
                let mut best: Option<(f64, usize, usize)> = None;
                for (i, a) in out.iter().enumerate() {
                    for (j, b) in out.iter().enumerate().skip(i + 1) {
                        let far = if touches(a, b) { 0.0 } else { gap(a, b) };
                        let whole = union(a, b);
                        let is_apart = || {
                            let meets =
                                |c: &Box4| is_large(c) && touches(c, &whole) && !touches(c, a) && !touches(c, b);
                            keeps_large && far > CLOSE && (is_large(a) && is_large(b) || out.iter().any(meets))
                        };
                        if far <= reach && best.is_none_or(|b| far < b.0) && !is_apart() && !adds_flow(&[a, b], &whole)
                        {
                            best = Some((far, i, j));
                        }
                    }
                }
                let Some((_, i, j)) = best else { break };
                out[i] = union(&out[i], &out[j]);
                out.remove(j);
            }
            out
        };
        let names = self.captions();
        // What stands below the name of a table is one.
        let titles: Vec<Box4> = self.lines.iter().filter(|l| l.role == Role::TableName).map(|l| l.bbox).collect();
        let is_titled = |c: &Box4| {
            let is_above = |n: &&Box4| {
                ((-6.0..45.0).contains(&(c[1] - n[3])) || inside(n, c) > 0.8 && n[3] < c[1] + 0.3 * height(c))
                    && common((n[0], n[2]), (c[0], c[2])) > 0.5 * width(n).min(width(c))
            };
            titles.iter().any(|n| is_above(&n))
        };
        let tables: Vec<Box4> = join(&drawings, CLOSE, false).into_iter().filter(is_titled).collect();
        drawings.retain(|d| !tables.iter().any(|t| inside(d, t) > 0.9));

        let drawings = join(&drawings, CLOSE, false);
        // Every drawing goes to the caption below it, if no text is between.
        let mut owners: Vec<Option<usize>> = vec![None; drawings.len()];
        let mut found: Vec<Option<Box4>> = vec![None; names.len()];
        for from_above in [true, false] {
            let is_free: Vec<bool> = found.iter().map(Option::is_none).collect();
            for (d, owner) in drawings.iter().zip(&mut owners).filter(|d| d.1.is_none()) {
                let distance = |c: &Box4| {
                    if inside(c, d) > 0.8 {
                        return Some(0.0);
                    }
                    let is_below = c[1] >= d[3] - 6.0;
                    let across = common((d[0], d[2]), (c[0], c[2])) > 0.3 * width(d).min(width(c));
                    let level = common((d[1], d[3]), (c[1], c[3])) > 0.3 * height(d).min(height(c));
                    let fits = if from_above { is_below && across } else { across || level };
                    (fits && gap(d, c) < 0.2 * self.size[1] && !adds_flow(&[d, c], &union(d, c))).then(|| gap(d, c))
                };
                let near = names.iter().enumerate().filter(|n| is_free[n.0]);
                let near = near.filter_map(|(n, c)| Some((n, distance(&c.1)?)));
                if let Some((n, _)) = near.min_by(|a, b| a.1.total_cmp(&b.1)) {
                    *owner = Some(n);
                    found[n] = Some(found[n].map_or(*d, |b| union(&b, d)));
                }
            }
            // The other parts of these figures, the nearest first.
            loop {
                let mut best: Option<(f64, usize, usize)> = None;
                for (i, d) in drawings.iter().enumerate().filter(|d| owners[d.0].is_none()) {
                    for (n, f) in found.iter().enumerate() {
                        let Some(f) = f else { continue };
                        let far = gap(d, f);
                        let is_part = far < 0.15 * self.size[1]
                            && best.is_none_or(|b| far < b.0)
                            && !adds_flow(&[d, f], &union(d, f))
                            && !(far > CLOSE && self.is_other_figure(d, f, &names[n].1, &drawings, &owners));
                        if is_part {
                            best = Some((far, i, n));
                        }
                    }
                }
                let Some((_, i, n)) = best else { break };
                owners[i] = Some(n);
                found[n] = found[n].map(|b| union(&b, &drawings[i]));
            }
        }
        let has_size = |b: &Box4| width(b) >= 24.0 && height(b) >= 24.0;
        // Faint drawings and photos leave no connected ink, but a caption with
        // space above it.
        for (n, (_, caption)) in names.iter().enumerate() {
            let others = names.iter().map(|c| Some(c.1)).chain(found.iter().copied()).enumerate();
            let others = others.filter(|(i, _)| i % names.len() != n);
            let others: Vec<Box4> = others.filter_map(|(_, b)| b).collect();
            let Some(zone) = self.zone(caption, &flow, &tables, &others) else { continue };
            let is_faint = found[n].is_none_or(|b| area(&b) < 0.2 * area(&zone));
            for (i, d) in drawings.iter().enumerate() {
                let Some(own) = found[n].filter(|_| owners[i].is_none() && inside(d, &zone) > 0.9) else { continue };
                if !self.is_other_figure(d, &own, caption, &drawings, &owners) {
                    owners[i] = Some(n);
                    found[n] = Some(union(&own, d));
                }
            }
            if is_faint {
                found[n] = ink.fill(&zone, found[n], &found, n, &self.lines);
            }
            // What was read there belongs to the figure, too.
            if let Some(own) = found[n] {
                let is_free = |b: &Box4| {
                    !found.iter().enumerate().any(|(i, f)| i != n && f.is_some_and(|f| touches(&f, b)))
                        && !drawings.iter().zip(&owners).any(|(d, o)| o.is_none() && touches(d, b))
                };
                let labels = self
                    .lines
                    .iter()
                    .zip(&is_prose)
                    .filter(|l| !l.1 && l.0.words >= 2 && l.0.long_words > 0 && height(&l.0.bbox) < 30.0)
                    .map(|l| l.0.bbox);
                let labels = labels.filter(|b| inside(b, &zone) > 0.9 && b[1] > own[1] && is_free(b));
                found[n] = Some(labels.fold(own, |a, b| union(&a, &b)));
            }
        }
        let mut out: Vec<Figure> = Vec::new();
        for ((block, _), bbox) in names.iter().zip(&found) {
            if let Some(bbox) = bbox.filter(has_size) {
                out.push(Figure { bbox, labels: Vec::new(), is_image: false, caption: Some(*block) });
            }
        }
        let rest: Vec<Box4> = drawings.iter().zip(&owners).filter(|d| d.1.is_none()).map(|d| *d.0).collect();
        let clusters = join(&rest, REACH * self.size[1], true);
        let groups = join(&rest, REACH * self.size[1], false);
        let ruled: Vec<Box4> = clusters.iter().filter(|c| ink.is_ruled(c)).copied().collect();
        for c in &clusters {
            // A photo leaves many small pieces.
            let parts = if ink.darkness(c) > PHOTO { &drawings } else { &ink.drawings };
            let largest = parts.iter().filter(|d| inside(d, c) > 0.9).map(area).fold(0.0, f64::max);
            let letters = ink.letters(c);
            let is_ruled = ink.is_ruled(c);
            // Handwriting, whose letters are connected.
            let is_written = self.lines.iter().any(|l| l.role == Role::Body && inside(c, &l.bbox) > 0.8);
            // The parts of a form are apart, too.
            let whole = groups.iter().find(|g| inside(c, g) > 0.9).unwrap_or(c);
            let is_text =
                |l: &&Line| inside(&l.bbox, whole) > 0.5 && !ruled.iter().any(|r| r != c && inside(&l.bbox, r) > 0.5);
            let words = self.lines.iter().filter(is_text).map(|l| l.long_words).sum::<usize>();
            // Several small charts.
            let panels = drawings.iter().filter(|d| inside(d, c) > 0.9 && area(d) > 0.01 * self.area());
            let is_group = panels.filter(|d| ink.crossed(d) > CROSSED && ink.letters(d) < LETTERS).count() >= 3;
            let is_drawing = (largest >= LEAST * self.area() || is_group)
                && ink.crossed(c) >= CROSSED
                && letters < PRINT
                && (letters < 0.9 * PRINT || words < 10)
                && !is_ruled
                && !is_written
                && words < WORDS
                && !is_titled(c)
                && !self.is_cover(c);
            if is_drawing && !out.iter().any(|f| f.bbox == *c) {
                out.push(Figure { bbox: *c, labels: Vec::new(), is_image: false, caption: None });
            }
        }
        // Headers and footers belong to no figure.
        let headers: Vec<Box4> = self.lines.iter().filter(|l| l.role == Role::Other).map(|l| l.bbox).collect();
        let is_free = |s: &&Box4| !headers.iter().chain(&flow).any(|h| inside(s, h) > 0.5);
        let specks: Vec<&Box4> = ink.specks.iter().filter(is_free).collect();
        let others: Vec<Box4> = out.iter().map(|f| f.bbox).collect();
        for (i, figure) in out.iter_mut().enumerate() {
            let is_free_of = |b: &Box4, own: &Box4| {
                !others.iter().enumerate().any(|(j, o)| i != j && touches(b, o) && !touches(own, o))
            };
            let caption = names.iter().find(|c| Some(c.0) == figure.caption).map(|c| c.1);
            // What is between a figure and its caption is part of the figure.
            if let Some(c) = caption.filter(|c| c[1] >= figure.bbox[3]) {
                let between = [figure.bbox[0], figure.bbox[3], figure.bbox[2], c[1]];
                let own = specks.iter().filter(|s| inside(s, &between) > 0.9).fold(figure.bbox, |b, s| union(&b, s));
                if !adds_flow(&[&figure.bbox], &own) {
                    figure.bbox = own;
                }
            }
            // Dust must not lead from one mark to the next across the page.
            for _ in 0..3 {
                let start = figure.bbox;
                for speck in &specks {
                    let wider = union(&figure.bbox, speck);
                    let is_free = caption.is_none_or(|c| inside(&c, &figure.bbox) > 0.8 || !touches(&wider, &c));
                    if gap(speck, &start) < 8.0
                        && is_free
                        && is_free_of(&wider, &figure.bbox)
                        && !adds_flow(&[&figure.bbox], &wider)
                    {
                        figure.bbox = wider;
                    }
                }
            }
        }
        // Whatever was read in a figure is a label.
        for (line, is_prose) in self.lines.iter_mut().zip(&is_prose) {
            let is_in = |f: &Figure| inside(&line.bbox, &grow(&f.bbox, 3.0)) > 0.7;
            if !is_prose && out.iter().any(is_in) {
                line.role = Role::Label;
            }
        }
        let mut out = self.with_labels(out);
        out.iter_mut().for_each(|f| f.bbox = f.bbox.map(|v| v * unit));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of 600 x 800 points, one pixel for each half point.
    struct Sheet(Gray);

    impl Sheet {
        fn new() -> Self {
            Self(Image::new(1200, 1600, 255))
        }

        fn dot(&mut self, x: f64, y: f64) {
            let (x, y) = ((x * 2.0) as usize, (y * 2.0) as usize);
            (y..y + 2).for_each(|y| self.0.row_mut(y)[x..x + 2].fill(0));
        }

        fn stroke(mut self, from: [f64; 2], to: [f64; 2]) -> Self {
            let steps = 4 * (from[0] - to[0]).abs().max((from[1] - to[1]).abs()) as usize;
            for i in 0..=steps {
                let t = i as f64 / steps as f64;
                self.dot(from[0] + t * (to[0] - from[0]), from[1] + t * (to[1] - from[1]));
            }
            self
        }

        /// Rules with `rows` rows and columns.
        fn grid(mut self, b: Box4, rows: usize) -> Self {
            for i in 0..=rows {
                let t = i as f64 / rows as f64;
                let (x, y) = (b[0] + t * (b[2] - b[0]), b[1] + t * (b[3] - b[1]));
                self = self.stroke([b[0], y], [b[2], y]).stroke([x, b[1]], [x, b[3]]);
            }
            self
        }

        /// Marks as large as letters.
        fn letters(mut self, b: Box4) -> Self {
            let (mut x, mut y) = (b[0], b[1]);
            while y < b[3] {
                self = self.stroke([x, y], [x + 5.0, y]).stroke([x, y], [x, y + 7.0]);
                x += 9.0;
                if x > b[2] {
                    (x, y) = (b[0], y + 14.0);
                }
            }
            self
        }

        fn figures(self, lines: Vec<Line>) -> Vec<Figure> {
            let mut page = Page::new([600.0, 800.0], Vec::new());
            page.lines = lines;
            page.read_scan(&self.0);
            page.figures()
        }
    }

    fn line(bbox: Box4, role: Role, words: usize, block: usize) -> Line {
        Line { bbox, role, words, long_words: words, block }
    }

    fn plot() -> Sheet {
        Sheet::new().grid([100.0, 100.0, 500.0, 400.0], 6).stroke([100.0, 390.0], [480.0, 110.0])
    }

    #[test]
    fn a_drawing_above_a_caption() {
        // With the numbers at its axis, and what was read from it as a table.
        let sheet = plot().letters([110.0, 410.0, 480.0, 412.0]);
        let caption = line([150.0, 440.0, 450.0, 452.0], Role::Caption, 6, 1);
        let found = sheet.figures(vec![line([100.0, 200.0, 500.0, 230.0], Role::Table, 9, 0), caption]);
        assert_eq!(found.len(), 1);
        let b = found[0].bbox;
        assert!(b[0] <= 100.0 && b[1] <= 100.0 && b[2] >= 500.0 && (415.0..440.0).contains(&b[3]), "{b:?}");
        assert_eq!(found[0].caption, Some(1));
    }

    #[test]
    fn a_plot_needs_no_caption_but_a_table_and_a_frame_do() {
        assert_eq!(plot().figures(Vec::new()).len(), 1);
        let table = || Sheet::new().grid([100.0, 100.0, 500.0, 400.0], 6).letters([104.0, 104.0, 496.0, 396.0]);
        assert_eq!(table().figures(Vec::new()), []);
        let frame = || Sheet::new().grid([100.0, 100.0, 500.0, 700.0], 1);
        assert_eq!(frame().figures(Vec::new()), []);
        assert_eq!(frame().figures(vec![line([150.0, 710.0, 450.0, 722.0], Role::Caption, 6, 1)]).len(), 1);
    }

    fn four_plots() -> Sheet {
        let places = [[60.0, 100.0], [320.0, 100.0], [60.0, 400.0], [320.0, 400.0]];
        places.into_iter().fold(Sheet::new(), |sheet, [x, y]| {
            sheet.grid([x, y, x + 220.0, y + 220.0], 5).stroke([x, y + 200.0], [x + 210.0, y + 10.0])
        })
    }

    #[test]
    fn four_plots_are_four_figures() {
        assert_eq!(four_plots().figures(Vec::new()).len(), 4);
        // Only one of the captions could be read.
        let caption = line([80.0, 326.0, 150.0, 336.0], Role::Caption, 2, 1);
        let found = four_plots().figures(vec![caption]);
        assert_eq!(found.len(), 4);
        let named: Vec<&Figure> = found.iter().filter(|f| f.caption.is_some()).collect();
        assert!(named.len() == 1 && named[0].bbox[2] < 300.0 && named[0].bbox[3] < 340.0, "{named:?}");
    }

    #[test]
    fn a_caption_below_the_middle_of_all_joins_them() {
        let caption = line([100.0, 640.0, 500.0, 652.0], Role::Caption, 12, 1);
        let found = four_plots().figures(vec![caption]);
        assert_eq!(found.len(), 1);
        assert!(found[0].bbox[0] <= 60.0 && found[0].bbox[1] <= 100.0 && found[0].bbox[2] >= 540.0);
    }

    #[test]
    fn a_table_with_a_name_is_no_figure() {
        let name = line([200.0, 80.0, 400.0, 92.0], Role::TableName, 5, 0);
        assert_eq!(plot().figures(vec![name]), []);
    }

    #[test]
    fn the_frame_of_a_cover_is_no_figure() {
        let cover = || Sheet::new().grid([60.0, 60.0, 540.0, 740.0], 1).stroke([70.0, 100.0], [500.0, 700.0]);
        assert_eq!(cover().figures(Vec::new()).len(), 1);
        assert_eq!(cover().figures(vec![line([150.0, 200.0, 450.0, 220.0], Role::Heading, 5, 0)]), []);
    }

    #[test]
    fn a_stippled_drawing_needs_a_caption() {
        let dots = || {
            let places = (0..400).map(|i| (150.0 + f64::from(i % 20) * 12.0, 200.0 + f64::from(i / 20) * 9.0));
            places.fold(Sheet::new(), |sheet, (x, y)| sheet.stroke([x, y], [x + 4.0, y + 2.0]))
        };
        assert_eq!(dots().figures(Vec::new()), []);
        let found = dots().figures(vec![line([150.0, 400.0, 400.0, 412.0], Role::Caption, 6, 1)]);
        assert_eq!(found.len(), 1);
        assert!(found[0].bbox[0] <= 150.0 && found[0].bbox[1] <= 200.0 && found[0].bbox[3] >= 370.0);
    }

    #[test]
    fn a_form_is_no_figure() {
        let words = (0..10).map(|i| 110.0 + 28.0 * f64::from(i));
        let form = words.enumerate().map(|(i, y)| line([110.0, y, 300.0, y + 10.0], Role::Label, 5, i)).collect();
        assert_eq!(plot().figures(form), []);
    }

    #[test]
    fn a_paragraph_parts_two_figures() {
        let sheet = plot().grid([100.0, 500.0, 500.0, 700.0], 4).stroke([100.0, 510.0], [490.0, 690.0]);
        let mut lines: Vec<Line> = (0..3)
            .map(|i| 420.0 + 14.0 * f64::from(i))
            .map(|y| line([80.0, y, 520.0, y + 11.0], Role::Body, 12, 7))
            .collect();
        assert_eq!(plot().figures(lines.clone()).len(), 1);
        let caption = line([150.0, 720.0, 450.0, 732.0], Role::Caption, 6, 8);
        lines.push(caption);
        let found = sheet.figures(lines);
        assert_eq!(found.iter().map(|f| f.caption).collect::<Vec<_>>(), [Some(8), None]);
    }

    #[test]
    fn a_page_as_large_as_a_poster_is_the_same() {
        let mut page = Page::new([6000.0, 8000.0], Vec::new());
        page.read_scan(&plot().0);
        let found = page.figures();
        assert_eq!(found.len(), 1);
        assert!((found[0].bbox[2] - 5000.0).abs() < 60.0, "{:?}", found[0].bbox);
    }
}
