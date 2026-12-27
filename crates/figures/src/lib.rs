//! Finds the figures of a page from what is drawn on it: images, and drawings
//! made of paths, which have no object of their own. No model is involved.
//!
//! Marks that touch form a cluster. A cluster is a figure if it looks like
//! one (an image, curves and slanted lines), or if a caption says so. The
//! caption also joins the panels of a figure, and labels at its edge become
//! part of it.

mod geometry;
mod pixels;

use std::collections::HashMap;

use imgops::{Image, connected_components};
use pdfium::Mark;

pub use geometry::{Box4, area, inside, shared};
use geometry::{common, gap, grow, height, hull, touches, union, width};
pub use pixels::trim;

/// What a line of text is, as far as the layout knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Part of a paragraph or a list: no figure grows over it.
    Body,
    Heading,
    /// The caption of a figure.
    Caption,
    /// Part of another caption, a footnote, or a header or footer.
    Other,
    /// Part of a table or an equation. The layout also takes the numbers at
    /// the axes of a plot for one.
    Table,
    /// Short text that may be a label in a figure.
    Label,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub bbox: Box4,
    pub role: Role,
    /// The number of the block that the line belongs to; captions with the
    /// same number are one.
    pub block: usize,
}

/// A page as it is shown, in points.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub size: [f64; 2],
    pub marks: Vec<Mark>,
    pub lines: Vec<Line>,
    has_scan: bool,
    /// Ink of a scan that no text was read from.
    specks: Vec<Box4>,
}

impl Page {
    pub fn new(size: [f64; 2], marks: Vec<Mark>) -> Self {
        Self { size, marks, ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub bbox: Box4,
    /// The lines that are its labels.
    pub labels: Vec<usize>,
    /// Whether it is an image, not a drawing.
    pub is_image: bool,
    /// The block of its caption.
    pub caption: Option<usize>,
}

/// Marks that touch.
#[derive(Clone, Debug)]
struct Cluster {
    bbox: Box4,
    is_figure: bool,
    is_image: bool,
}

/// Rules, borders and backgrounds are no part of a figure on their own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Rule,
    Area,
}

/// The side of a cell of the grid on which marks are joined, in points.
const CELL: f64 = 2.0;
/// A mark that covers this much of the page is its background.
const BACKGROUND: f64 = 0.8;
/// The roles of text that is not in a table.
const TEXT: [Role; 5] = [Role::Body, Role::Heading, Role::Caption, Role::Other, Role::Label];

fn is_white(color: &[u8; 4]) -> bool {
    color[3] < 13 || color[..3].iter().all(|c| *c >= 250)
}

/// Removes the marks that are at the same place in the margins of several
/// pages: logos, headers, lines.
pub fn drop_repeated(pages: &mut [Page]) {
    let key = |m: &Mark| (m.bbox.map(|v| v.round() as i64), m.is_image);
    let mut seen: HashMap<_, usize> = HashMap::new();
    for page in pages.iter() {
        let mut keys: Vec<_> = page.marks.iter().map(key).collect();
        keys.sort_unstable();
        keys.dedup();
        keys.into_iter().for_each(|k| *seen.entry(k).or_default() += 1);
    }
    for page in pages {
        let [w, h] = page.size;
        let is_marginal = |b: &Box4| {
            b[3] < 0.18 * h || b[1] > 0.85 * h || b[2] < 0.15 * w || b[0] > 0.85 * w || area(b) < 0.02 * w * h
        };
        let often = |m: &Mark| if m.is_image { 2 } else { 3 };
        page.marks.retain(|m| seen[&key(m)] < often(m) || !is_marginal(&m.bbox));
    }
}

impl Page {
    fn area(&self) -> f64 {
        self.size[0] * self.size[1]
    }

    /// Whether a mark is a band along an edge of the page, from side to side.
    fn is_band(&self, b: &Box4) -> bool {
        let [w, h] = self.size;
        let across = |from: f64, to: f64, size: f64| from <= 0.015 * size && to >= 0.985 * size;
        let at_edge = |from: f64, to: f64, size: f64| (from <= 2.0 || to >= size - 2.0) && to - from < 0.35 * size;
        across(b[0], b[2], w) && at_edge(b[1], b[3], h) || across(b[1], b[3], h) && at_edge(b[0], b[2], w)
    }

    /// The marks that can be seen, without backgrounds.
    fn visible(&self) -> Vec<(&Mark, Shape)> {
        let mut out: Vec<(&Mark, Shape)> = Vec::new();
        let mut dark: Vec<&Mark> = Vec::new();
        for mark in &self.marks {
            let b = &mark.bbox;
            let has_color = mark.is_image || mark.fill.iter().chain(&mark.stroke).any(|c| !is_white(c));
            // White shapes only show on something else.
            if !has_color && !dark.iter().any(|d| area(&d.bbox) > area(b) && inside(b, &d.bbox) > 0.95) {
                continue;
            }
            if has_color && (mark.is_image || mark.fill.is_some_and(|f| !is_white(&f))) {
                dark.push(mark);
            }
            let share = area(b) / self.area();
            let is_frame = !mark.is_image && !mark.is_slanted;
            if share > BACKGROUND || is_frame && share > 0.7 || self.is_band(b) {
                continue;
            }
            // The blurred shadow of a line of text is an image, too.
            if mark.is_image && self.text_share(b, &TEXT) > 0.3 {
                continue;
            }
            let (short, long) = (width(b).min(height(b)), width(b).max(height(b)));
            let is_rule = !mark.is_image && !mark.is_slanted && short <= 3.0 && long >= 8.0;
            out.push((mark, if is_rule { Shape::Rule } else { Shape::Area }));
        }
        out
    }

    /// The share of a box that lines of text cover.
    fn text_share(&self, b: &Box4, roles: &[Role]) -> f64 {
        let lines = self.lines.iter().filter(|l| roles.contains(&l.role));
        lines.map(|l| shared(&l.bbox, b)).sum::<f64>() / area(b).max(1.0)
    }

    /// Joins areas that touch or nearly do.
    fn clusters(&self, marks: &[(&Mark, Shape)]) -> Vec<Cluster> {
        let cells = |v: f64| (v / CELL).ceil().max(1.0) as usize;
        let (w, h) = (cells(self.size[0]) + 1, cells(self.size[1]) + 1);
        let mut grid = Image::new(w, h, false);
        let span = |b: &Box4, i: usize, end: usize| {
            let from = ((b[i] / CELL).floor() - 1.0).max(0.0) as usize;
            let to = ((b[i + 2] / CELL).ceil() + 1.0).max(0.0) as usize;
            from.min(end)..to.min(end)
        };
        let areas: Vec<&Mark> = marks.iter().filter(|m| m.1 == Shape::Area).map(|m| m.0).collect();
        for mark in &areas {
            for y in span(&mark.bbox, 1, h) {
                grid.row_mut(y)[span(&mark.bbox, 0, w)].fill(true);
            }
        }
        let (labels, found) = connected_components(&grid, true);
        let mut members: Vec<Vec<&Mark>> = vec![Vec::new(); found.len()];
        for mark in areas {
            let (x, y) = (span(&mark.bbox, 0, w), span(&mark.bbox, 1, h));
            if !x.is_empty() && !y.is_empty() {
                members[labels.row(y.start)[x.start] as usize - 1].push(mark);
            }
        }
        members.iter().filter_map(|m| self.cluster(m)).collect()
    }

    fn cluster(&self, marks: &[&Mark]) -> Option<Cluster> {
        let bbox = hull(marks.iter().map(|m| &m.bbox))?;
        let least = |b: &Box4| width(b) >= 12.0 || height(b) >= 12.0;
        let glyph = |m: &&&Mark| !m.is_image && height(&m.bbox) < 20.0 && width(&m.bbox) < 24.0;
        let small = marks.iter().filter(glyph).count();
        // Letters drawn as shapes.
        let is_lettering =
            small >= 6 && small * 10 >= marks.len() * 9 && marks.iter().filter(glyph).all(|m| m.fill.is_some());
        let image_area: f64 = marks.iter().filter(|m| m.is_image).map(|m| area(&m.bbox)).sum();
        let drawn = hull(marks.iter().filter(|m| m.is_slanted && least(&m.bbox)).map(|m| &m.bbox));
        let fills = |b: &Box4| width(b) >= 0.5 * width(&bbox) && height(b) >= 0.5 * height(&bbox);
        let has_text = self.text_share(&bbox, &[Role::Body]) > 0.3;
        let is_box = |m: &&&Mark| !m.is_image && !m.is_slanted && width(&m.bbox) >= 24.0 && height(&m.bbox) >= 10.0;
        let is_chart = marks.iter().filter(|m| m.is_connector).count() >= 2 && marks.iter().filter(is_box).count() >= 2;
        let is_drawn = !is_lettering && !has_text && (is_chart || drawn.is_some_and(|d| fills(&d)));
        let is_image = image_area >= 0.5 * area(&bbox);
        Some(Cluster { bbox, is_figure: is_drawn || image_area >= 0.25 * area(&bbox), is_image })
    }

    /// Whether text of the document's own flow is in a box, and not in one of
    /// the clusters.
    fn has_flow(&self, b: &Box4, clusters: &[&Cluster]) -> bool {
        self.lines.iter().any(|l| {
            l.role != Role::Label
                && inside(&l.bbox, b) > 0.5
                && !clusters.iter().any(|c| inside(&l.bbox, &c.bbox) > 0.8)
        })
    }

    /// The captions: number of the block, and box.
    fn captions(&self) -> Vec<(usize, Box4)> {
        let mut out: Vec<(usize, Box4)> = Vec::new();
        for line in self.lines.iter().filter(|l| l.role == Role::Caption) {
            match out.iter_mut().find(|c| c.0 == line.block) {
                Some(known) => known.1 = union(&known.1, &line.bbox),
                None => out.push((line.block, line.bbox)),
            }
        }
        out
    }

    /// The clusters between a caption and the text beyond them.
    fn near_caption(&self, caption: &Box4, is_above: bool, clusters: &[Cluster]) -> Vec<usize> {
        let span = |b: &Box4| (b[0], b[2]);
        let is_beside = |b: &Box4| common(span(b), span(caption)) >= 0.5 * width(b).min(width(caption));
        let in_cluster = |l: &Line| clusters.iter().any(|c| inside(&l.bbox, &c.bbox) > 0.8);
        let limits = self.lines.iter().filter(|l| l.role != Role::Label && l.bbox != *caption);
        let limits = limits.filter(|l| common(span(&l.bbox), span(caption)) > 0.0 && !in_cluster(l));
        let limit = if is_above {
            let above = limits.map(|l| l.bbox[3]).filter(|y| *y <= caption[1] + 3.0);
            above.fold(0.0, f64::max)
        } else {
            limits.map(|l| l.bbox[1]).filter(|y| *y >= caption[3] - 3.0).fold(self.size[1], f64::min)
        };
        let is_in_zone = |b: &Box4| {
            let middle = (b[1] + b[3]) / 2.0;
            if is_above {
                middle > limit && b[3] <= caption[1] + 6.0
            } else {
                middle < limit && b[1] >= caption[3] - 6.0
            }
        };
        (0..clusters.len()).filter(|&i| is_in_zone(&clusters[i].bbox) && is_beside(&clusters[i].bbox)).collect()
    }

    /// Adds the drawings beside the ones found, if no other caption has them
    /// and no text is between.
    fn add_panels(&self, found: &mut Vec<usize>, clusters: &[Cluster], owned: &[Box4]) {
        let Some(mut bbox) = hull(found.iter().map(|&i| &clusters[i].bbox)) else { return };
        for (i, c) in clusters.iter().enumerate() {
            let overlap = common((c.bbox[1], c.bbox[3]), (bbox[1], bbox[3]));
            let is_level = overlap >= 0.6 * height(&c.bbox).max(height(&bbox));
            let wider = union(&bbox, &c.bbox);
            if c.is_figure && is_level && !owned.contains(&c.bbox) && !self.adds_flow(&bbox, &wider) {
                found.push(i);
                bbox = wider;
            }
        }
    }

    /// Adds the labels and lines at the edge of a figure.
    fn complete(&self, bbox: Box4, rules: &[&Mark]) -> Box4 {
        let reach = if self.has_scan { 6.0 } else { 10.0 };
        let mut out = bbox;
        for _ in 0..6 {
            let before = out;
            let labels = self.lines.iter().filter(|l| l.role == Role::Label && !self.has_scan).map(|l| &l.bbox);
            for label in labels.chain(&self.specks) {
                let wider = union(&out, label);
                if gap(label, &out) > reach || inside(label, &out) > 0.99 || self.adds_flow(&out, &wider) {
                    continue;
                }
                out = wider;
            }
            for rule in rules {
                let wider = union(&out, &rule.bbox);
                let is_part = width(&wider) <= 1.3 * width(&out) && height(&wider) <= 1.3 * height(&out);
                if is_part && touches(&grow(&rule.bbox, 2.0), &out) && !self.adds_flow(&out, &wider) {
                    out = wider;
                }
            }
            if out == before {
                break;
            }
        }
        out
    }

    /// Whether a larger box covers text of the flow that the smaller did not.
    fn adds_flow(&self, small: &Box4, large: &Box4) -> bool {
        let flow = self.lines.iter().filter(|l| l.role != Role::Label);
        flow.map(|l| (inside(&l.bbox, small), inside(&l.bbox, large))).any(|(a, b)| b > 0.2 && b > a + 0.1)
    }

    /// Tables and short headings that a drawing lies over are its labels, and
    /// so are the numbers along its axes.
    fn settle_labels(&mut self, clusters: &[Cluster]) {
        let mut tables: HashMap<usize, Box4> = HashMap::new();
        for line in self.lines.iter().filter(|l| l.role == Role::Table) {
            tables.entry(line.block).and_modify(|b| *b = union(b, &line.bbox)).or_insert(line.bbox);
        }
        let drawings = || clusters.iter().filter(|c| c.is_figure);
        let is_over = |b: &Box4, c: &Cluster| shared(b, &c.bbox) / area(b).min(area(&c.bbox)).max(1.0) > 0.3;
        let is_axis = |b: &Box4, c: &Cluster| {
            let is_beside = common((b[0], b[2]), (c.bbox[0], c.bbox[2])) > 0.8 * width(&c.bbox);
            is_beside && gap(b, &c.bbox) < 12.0 && height(b) < 0.5 * height(&c.bbox)
        };
        for line in &mut self.lines {
            line.role = match line.role {
                Role::Table
                    if drawings().any(|c| is_over(&tables[&line.block], c) || is_axis(&tables[&line.block], c)) =>
                {
                    Role::Label
                }
                Role::Table => Role::Other,
                Role::Heading if drawings().any(|c| !c.is_image && inside(&line.bbox, &c.bbox) > 0.3) => Role::Label,
                role => role,
            };
        }
    }

    pub fn figures(mut self) -> Vec<Figure> {
        let visible: Vec<(Mark, Shape)> = self.visible().into_iter().map(|(m, s)| (m.clone(), s)).collect();
        let marks: Vec<(&Mark, Shape)> = visible.iter().map(|(m, s)| (m, *s)).collect();
        let rules: Vec<&Mark> = marks.iter().filter(|m| m.1 == Shape::Rule).map(|m| m.0).collect();
        let mut clusters = self.clusters(&marks);
        self.settle_labels(&clusters);
        if std::env::var("FIGDBG").is_ok() {
            eprintln!("== page {:?}", self.size);
            for c in &clusters {
                eprintln!("C {:?} fig {} img {}", c.bbox.map(|v| v.round()), c.is_figure, c.is_image);
            }
            for l in &self.lines {
                eprintln!("L {:?} {:?} {}", l.bbox.map(|v| v.round()), l.role, l.block);
            }
        }
        let mut out: Vec<Figure> = Vec::new();
        let is_large = |b: &Box4| width(b) >= 24.0 && height(b) >= 24.0;
        let captions = self.captions();
        // A caption that is narrower than its figure has panels beside it.
        let zones: Vec<Vec<usize>> = captions
            .iter()
            .map(|(_, c)| [true, false].iter().flat_map(|above| self.near_caption(c, *above, &clusters)).collect())
            .collect();
        let owned: Vec<Box4> = zones.iter().flatten().map(|i| clusters[*i].bbox).collect();
        for (block, caption) in captions {
            // In the frame of its figure, or next to it.
            let around = clusters.iter().position(|c| inside(&caption, &c.bbox) > 0.8);
            let mut found = around.map(|i| vec![i]).unwrap_or_default();
            for is_above in [true, false] {
                if found.is_empty() {
                    found = self.near_caption(&caption, is_above, &clusters);
                    let near = |i: &usize| gap(&clusters[*i].bbox, &caption) < 40.0;
                    if !found.iter().any(|i| clusters[*i].is_figure) && (self.has_scan || !found.iter().any(near)) {
                        found.clear();
                    }
                }
            }
            self.add_panels(&mut found, &clusters, &owned);
            let parts: Vec<Cluster> = found.iter().map(|i| clusters[*i].clone()).collect();
            let Some(bbox) = hull(parts.iter().map(|c| &c.bbox)).filter(is_large) else { continue };
            clusters.retain(|c| inside(&c.bbox, &bbox) < 0.8);
            let is_image = parts.iter().all(|c| c.is_image);
            out.push(Figure { bbox: self.complete(bbox, &rules), is_image, caption: Some(block), labels: Vec::new() });
        }
        if self.has_scan {
            return self.with_labels(out);
        }
        self.join_drawings(&mut clusters);
        let least = 0.003 * self.area();
        for cluster in clusters.iter().filter(|c| c.is_figure && is_large(&c.bbox)) {
            let b = &cluster.bbox;
            let is_strip = width(b) > 12.0 * height(b) || height(b) > 12.0 * width(b);
            if area(b) < least || is_strip || out.iter().any(|f| inside(b, &f.bbox) > 0.5) {
                continue;
            }
            // An image without a caption has its labels in it.
            let bbox = if cluster.is_image { *b } else { self.complete(*b, &rules) };
            out.push(Figure { bbox, is_image: cluster.is_image, caption: None, labels: Vec::new() });
        }
        self.with_labels(out)
    }

    fn with_labels(&self, found: Vec<Figure>) -> Vec<Figure> {
        // The labels added to a figure may reach over its neighbour.
        let mut figures: Vec<Figure> = Vec::new();
        for mut figure in found {
            let is_over = |f: &Figure, figure: &Figure| {
                let least = area(&f.bbox).min(area(&figure.bbox));
                shared(&f.bbox, &figure.bbox) > 0.2 * least && (f.caption.is_none() || figure.caption.is_none())
            };
            while let Some(i) = figures.iter().position(|f| is_over(f, &figure)) {
                let other = figures.remove(i);
                figure.bbox = union(&figure.bbox, &other.bbox);
                figure.is_image &= other.is_image;
                figure.caption = figure.caption.or(other.caption);
            }
            figures.push(figure);
        }
        for figure in &mut figures {
            let is_label = |l: &Line| l.role == Role::Label && inside(&l.bbox, &figure.bbox) > 0.7;
            figure.labels = (0..self.lines.len()).filter(|&i| is_label(&self.lines[i])).collect();
        }
        figures
    }

    /// Joins the parts of a drawing that are a little apart, if nothing but
    /// labels is between them.
    fn join_drawings(&self, clusters: &mut Vec<Cluster>) {
        let reach = 0.06 * self.size[0].max(self.size[1]);
        let mut i = 0;
        while i < clusters.len() {
            let partner = (0..clusters.len()).find(|&j| {
                let (a, b) = (&clusters[i], &clusters[j]);
                let joined = union(&a.bbox, &b.bbox);
                i != j
                    && a.is_figure
                    && (touches(&a.bbox, &b.bbox) || !a.is_image && !b.is_image && gap(&a.bbox, &b.bbox) <= reach)
                    && area(&joined) < 0.7 * self.area()
                    && !self.has_flow(&joined, &[a, b])
            });
            match partner {
                Some(j) => {
                    let other = clusters[j].clone();
                    let own = &mut clusters[i];
                    own.is_image &= other.is_image;
                    own.bbox = union(&own.bbox, &other.bbox);
                    clusters.remove(j);
                    i = 0;
                }
                None => i += 1,
            }
        }
    }
}
