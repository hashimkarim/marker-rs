//! The figures of a scanned page, whose image is all there is.
//!
//! The text that was read from a drawing is mostly noise, and so is what the
//! layout makes of it. So the ink decides: a drawing is connected ink larger
//! than letters. A caption says which ink belongs to its figure; without one,
//! a large drawing is a figure if it is no frame and has few letters in it, as
//! a table would.

use std::collections::HashMap;

use imgops::{Gray, Image, connected_components, ink};

use crate::geometry::{Box4, area, common, gap, grow, height, inside, touches, union, width};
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
/// The share of the page that the largest drawing of a figure without a
/// caption has at least.
const LEAST: f64 = 0.04;
/// The least share of its box, in fifths of its sides, that a drawing crosses.
const CROSSED: f64 = 0.5;
/// The share of a table that its letters cover at least.
const LETTERS: f64 = 0.05;
/// More of a drawing than this is letters only in noise and in print.
const PRINT: f64 = 0.15;
/// A drawing without a caption has fewer words in it than a form or a cover.
const WORDS: usize = 40;
/// The share of the ink of rules and frames that is in no straight line.
const CURVED: f64 = 0.07;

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
}

impl Ink {
    fn read(image: &Gray, size: [f64; 2]) -> Self {
        let scale = [size[0] / image.w as f64, size[1] / image.h as f64];
        let mut mask = ink(image);
        mask.iter_mut().zip(&image.data).for_each(|(m, v)| *m |= *v < BLACK);
        let mask = Image::from_vec(image.w, image.h, mask);
        let (labels, found) = connected_components(&mask, true);
        let mut out = Ink::default();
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

    /// The share of a box that letters cover.
    fn letters(&self, b: &Box4) -> f64 {
        let is_letter = |s: &&Box4| {
            let (short, long) = (width(s).min(height(s)), width(s).max(height(s)));
            (4.0..24.0).contains(&long) && short >= 1.5 && inside(s, b) > 0.9
        };
        self.specks.iter().filter(is_letter).map(area).sum::<f64>() / area(b).max(1.0)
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
        self.lines.iter().map(|l| l.role == Role::Body && is_dense(l) || l.role == Role::Caption).collect()
    }

    pub(crate) fn scan_figures(mut self) -> Vec<Figure> {
        let ink = self.ink.take().unwrap_or_default();
        let unit = self.unit();
        self.size = self.size.map(|v| v / unit);
        self.lines.iter_mut().for_each(|l| l.bbox = l.bbox.map(|v| v / unit));
        let mut is_prose = self.prose();
        // What was read over a drawing is no paragraph.
        for (line, is_prose) in self.lines.iter().zip(&mut is_prose) {
            let is_over = |d: &Box4| inside(&line.bbox, d) > 0.6 && ink.crossed(d) > CROSSED;
            *is_prose &= line.role == Role::Caption || !ink.drawings.iter().any(is_over);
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
        let mut clusters: Vec<Box4> = ink.drawings.iter().filter(|d| !is_print(d)).copied().collect();
        let reach = REACH * self.size[1];
        let mut i = 0;
        while i < clusters.len() {
            let partner = (0..clusters.len()).find(|&j| {
                let (a, b) = (&clusters[i], &clusters[j]);
                i != j && (touches(a, b) || gap(a, b) <= reach) && !adds_flow(&[a, b], &union(a, b))
            });
            match partner {
                Some(j) => {
                    clusters[i] = union(&clusters[i], &clusters[j]);
                    clusters.remove(j);
                    i = 0;
                }
                None => i += 1,
            }
        }
        let mut out: Vec<Figure> = Vec::new();
        for (block, caption) in self.captions() {
            let around = |c: &&Box4| inside(&caption, c) > 0.8;
            let near = |c: &&Box4| {
                let is_beside = common((c[0], c[2]), (caption[0], caption[2])) > 0.3 * width(c).min(width(&caption));
                let is_level = common((c[1], c[3]), (caption[1], caption[3])) > 0.3 * height(c).min(height(&caption));
                (is_beside || is_level) && !adds_flow(&[c, &caption], &union(c, &caption))
            };
            let distance = |c: &Box4| {
                // A caption stands below its figure more often than above.
                gap(c, &caption) + if c[1] >= caption[3] - 6.0 { 30.0 } else { 0.0 }
            };
            let free: Vec<Box4> = clusters.iter().filter(|c| !out.iter().any(|f| f.bbox == **c)).copied().collect();
            let own = free.iter().find(around).or_else(|| {
                free.iter()
                    .filter(near)
                    .filter(|c| distance(c) < 0.2 * self.size[1])
                    .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            });
            if let Some(own) = own.filter(|c| width(c) >= 24.0 && height(c) >= 24.0) {
                out.push(Figure { bbox: *own, labels: Vec::new(), is_image: false, caption: Some(block) });
            }
        }
        // The other parts of these figures.
        clusters.retain(|c| !out.iter().any(|f| f.bbox == *c));
        for figure in &mut out {
            while let Some(i) = clusters.iter().position(|c| {
                gap(c, &figure.bbox) < 0.15 * self.size[1] && !adds_flow(&[c, &figure.bbox], &union(c, &figure.bbox))
            }) {
                figure.bbox = union(&figure.bbox, &clusters.remove(i));
            }
        }
        for c in &clusters {
            let largest = ink.drawings.iter().filter(|d| inside(d, c) > 0.9).map(area).fold(0.0, f64::max);
            let letters = ink.letters(c);
            let is_ruled = letters > LETTERS && ink.curved(c) < CURVED;
            // Handwriting, whose letters are connected.
            let is_written = self.lines.iter().any(|l| l.role == Role::Body && inside(c, &l.bbox) > 0.8);
            let words = self.lines.iter().filter(|l| inside(&l.bbox, c) > 0.5).map(|l| l.long_words).sum::<usize>();
            let is_drawing = largest >= LEAST * self.area()
                && ink.crossed(c) >= CROSSED
                && letters < PRINT
                && !is_ruled
                && !is_written
                && words < WORDS;
            if is_drawing && !out.iter().any(|f| f.bbox == *c) {
                out.push(Figure { bbox: *c, labels: Vec::new(), is_image: false, caption: None });
            }
        }
        // Headers and footers belong to no figure.
        let headers: Vec<Box4> = self.lines.iter().filter(|l| l.role == Role::Other).map(|l| l.bbox).collect();
        let specks: Vec<&Box4> = ink.specks.iter().filter(|s| !headers.iter().any(|h| inside(s, h) > 0.5)).collect();
        let names = self.captions();
        for figure in &mut out {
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
                    if gap(speck, &start) < 8.0 && is_free && !adds_flow(&[&figure.bbox], &wider) {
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
