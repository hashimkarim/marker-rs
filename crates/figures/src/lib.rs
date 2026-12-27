//! Finds the figures of a page from what is drawn on it: images, and drawings
//! made of paths, which have no object of their own. No model is involved.
//!
//! Marks that touch form a cluster. A cluster is a figure if it looks like
//! one (an image, curves and slanted lines), or if a caption says so. The
//! caption also joins the panels of a figure, and labels at its edge become
//! part of it.

mod geometry;
mod pixels;
mod scan;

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
    /// The caption of a table.
    TableName,
    /// Part of a table or an equation. The layout also takes the numbers at
    /// the axes of a plot for one.
    Table,
    /// Short text that may be a label in a figure.
    Label,
    /// Labels all over a drawing that were joined to one line.
    Joined,
}

impl Role {
    /// Whether a figure may grow over it.
    pub fn is_loose(self) -> bool {
        matches!(self, Self::Label | Self::Joined)
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub bbox: Box4,
    pub role: Role,
    pub words: usize,
    /// Of these, the words with three letters or more.
    pub long_words: usize,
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
    ink: Option<scan::Ink>,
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
    /// Icons in the cells of a table: a figure only if a caption says so.
    is_table: bool,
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
const TEXT: [Role; 6] = [Role::Body, Role::Heading, Role::Caption, Role::Other, Role::TableName, Role::Label];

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

/// Whether a mark is as small as the head of an arrow, and filled.
fn is_head(m: &Mark) -> bool {
    let (w, h) = (width(&m.bbox), height(&m.bbox));
    !m.is_image && m.is_slanted && m.fill.is_some() && w.min(h) >= 1.5 && (3.0..14.0).contains(&w.max(h))
}

fn is_thin(b: &Box4) -> bool {
    width(b).min(height(b)) <= 3.0 && width(b).max(height(b)) >= 5.0
}

/// The arrows: heads with a line that ends at them.
fn arrows<'a>(marks: &[&'a Mark]) -> Vec<(&'a Mark, &'a Mark)> {
    let lines: Vec<&&Mark> = marks.iter().filter(|m| !m.is_image && m.stroke.is_some() && !is_head(m)).collect();
    // Points in a plot are as small, and very many.
    let heads: Vec<&&Mark> = marks.iter().filter(|m| is_head(m)).collect();
    if heads.len() > 200 {
        return Vec::new();
    }
    let line = |head: &Mark| {
        let is_end = |l: &&&&Mark| {
            let (b, h) = (&l.bbox, &head.bbox);
            (is_thin(b) || l.is_connector || l.is_slanted)
                && width(b).max(height(b)) >= 5.0
                && gap(b, h) < 2.0
                && inside(b, h) < 0.8
                && (b[0] >= h[0] - 1.0 || b[2] <= h[2] + 1.0 || b[1] >= h[1] - 1.0 || b[3] <= h[3] + 1.0)
        };
        lines.iter().find(is_end).map(|l| **l)
    };
    heads.into_iter().filter_map(|h| Some((*h, line(h)?))).collect()
}

/// Whether marks are the points of a plot: many of one size.
fn has_points(marks: &[&Mark]) -> bool {
    let mut sizes: HashMap<[i64; 2], usize> = HashMap::new();
    for m in marks.iter().filter(|m| is_head(m)) {
        *sizes.entry([width(&m.bbox), height(&m.bbox)].map(|v| (2.0 * v).round() as i64)).or_default() += 1;
    }
    sizes.values().copied().max().is_some_and(|n| n >= 15)
}

/// The charts whose bars are among the marks: boxes as wide as each other, on
/// one line, not far apart, and of several heights. Also lying bars.
fn bar_charts(marks: &[&Mark]) -> Vec<Box4> {
    // As [along, base, thickness, length].
    let standing = |b: &Box4| [b[0], b[3], width(b), height(b)];
    let lying = |b: &Box4| [b[1], b[0], height(b), width(b)];
    let bars: Vec<&Box4> =
        marks.iter().filter(|m| !m.is_image && !m.is_slanted && m.fill.is_some()).map(|m| &m.bbox).collect();
    let mut out: Vec<Box4> = Vec::new();
    for view in [&standing as &dyn Fn(&Box4) -> [f64; 4], &lying] {
        for first in &bars {
            let [_, base, thickness, _] = view(first);
            if thickness < 3.0 || out.iter().any(|b| inside(first, b) > 0.9) {
                continue;
            }
            let is_equal = |b: &&&Box4| (view(b)[2] - thickness).abs() < 1.0 && (view(b)[1] - base).abs() < 1.0;
            let mut group: Vec<&Box4> = bars.iter().filter(is_equal).copied().collect();
            group.sort_by(|a, b| view(a)[0].total_cmp(&view(b)[0]));
            let is_far = group.windows(2).any(|w| view(w[1])[0] - view(w[0])[0] > 8.0 * thickness);
            let mut lengths: Vec<i64> = group.iter().map(|b| view(b)[3].round() as i64).collect();
            lengths.sort_unstable();
            lengths.dedup();
            if !is_far && lengths.len() >= 3 && lengths[lengths.len() - 1] >= 20 {
                out.extend(hull(group));
            }
        }
    }
    out
}

/// Tells photos apart that touch but are no parts of one rectangle.
fn separate_photos<'a>(marks: &[&'a Mark]) -> Vec<Vec<&'a Mark>> {
    let whole = marks.to_vec();
    let Some(bbox) = hull(marks.iter().map(|m| &m.bbox)) else { return Vec::new() };
    let photos: Vec<&Mark> =
        marks.iter().filter(|m| m.is_image && area(&m.bbox) > 0.2 * area(&bbox)).copied().collect();
    let covered: f64 = photos.iter().map(|m| area(&m.bbox)).sum();
    let is_apart = |a: &Mark, b: &Mark| shared(&a.bbox, &b.bbox) < 0.2 * area(&a.bbox).min(area(&b.bbox));
    let is_pair = |(i, a): (usize, &&Mark)| photos[i + 1..].iter().all(|b| is_apart(a, b));
    if photos.len() < 2 || !photos.iter().enumerate().all(is_pair) || !(0.5..0.85).contains(&(covered / area(&bbox))) {
        return vec![whole];
    }
    let mut out: Vec<Vec<&Mark>> = photos.iter().map(|p| vec![*p]).collect();
    for mark in marks.iter().filter(|m| !photos.iter().any(|p| std::ptr::eq(*p, **m))) {
        match photos.iter().position(|p| inside(&mark.bbox, &p.bbox) > 0.5) {
            Some(i) => out[i].push(mark),
            None => return vec![whole],
        }
    }
    out
}

/// Tells figures apart that touch and have captions side by side.
fn separate_named<'a>(marks: &[&'a Mark], captions: &[(usize, Box4)]) -> Vec<Vec<&'a Mark>> {
    let whole = marks.to_vec();
    let Some(bbox) = hull(marks.iter().map(|m| &m.bbox)) else { return Vec::new() };
    let is_near = |c: &&Box4| {
        let is_level = gap(c, &bbox) < 40.0 && (c[1] >= bbox[3] - 6.0 || c[3] <= bbox[1] + 6.0);
        is_level && common((c[0], c[2]), (bbox[0], bbox[2])) > 0.6 * width(c)
    };
    let mut own: Vec<&Box4> = captions.iter().map(|c| &c.1).filter(is_near).collect();
    own.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let is_row = own.windows(2).all(|w| w[1][0] > w[0][2] && common((w[0][1], w[0][3]), (w[1][1], w[1][3])) > 0.0);
    if own.len() < 2 || !is_row {
        return vec![whole];
    }
    // The cut goes through a gap between the captions, or near it.
    let mut out: Vec<Vec<&Mark>> = vec![whole];
    for pair in own.windows(2) {
        let (from, to) = (pair[0][0].midpoint(pair[0][2]), pair[1][0].midpoint(pair[1][2]));
        let middle = pair[0][2].midpoint(pair[1][0]);
        let Some(last) = out.pop() else { continue };
        let crossed = |x: f64| last.iter().filter(|m| m.bbox[0] < x - 1.5 && m.bbox[2] > x + 1.5).count();
        let edges = last.iter().flat_map(|m| [m.bbox[0], m.bbox[2]]).filter(|x| (from..to).contains(x));
        let cut = edges.filter(|x| crossed(*x) == 0).min_by(|a, b| (a - middle).abs().total_cmp(&(b - middle).abs()));
        let Some(cut) = cut else {
            out.push(last);
            continue;
        };
        let (left, right): (Vec<&Mark>, Vec<&Mark>) =
            last.into_iter().partition(|m| m.bbox[0].midpoint(m.bbox[2]) < cut);
        out.extend([left, right].into_iter().filter(|m| !m.is_empty()));
    }
    out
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

    /// Whether a mark is the frame or background of a text, not of a figure.
    fn holds_text(&self, m: &Mark) -> bool {
        // The frame of a figure may hold its title and notes, too.
        let is_named = |c: &Box4| {
            let b = &m.bbox;
            inside(c, b) > 0.8 || gap(c, b) < 40.0 && common((c[0], c[2]), (b[0], b[2])) > 0.5 * width(c)
        };
        if area(&m.bbox) < 0.6 * self.area() && self.captions().iter().any(|c| is_named(&c.1)) {
            return false;
        }
        if m.is_image || m.is_slanted {
            return false;
        }
        let own = || self.lines.iter().filter(|l| inside(&l.bbox, &m.bbox) > 0.8);
        if area(&m.bbox) > 0.06 * self.area() && own().filter(|l| l.words >= 3).count() >= 10 {
            return true;
        }
        // A photo with a text in one box.
        let is_part = |i: &Mark| i.is_image && inside(&i.bbox, &m.bbox) > 0.9 && area(&i.bbox) < 0.6 * area(&m.bbox);
        let is_beside = |i: &Mark| own().filter(|l| l.words >= 2 && shared(&l.bbox, &i.bbox) == 0.0).count() >= 3;
        if self.marks.iter().any(|i| is_part(i) && is_beside(i)) {
            return true;
        }
        let is_wide = width(&m.bbox) > 0.2 * self.size[0] && area(&m.bbox) > 0.01 * self.area();
        is_wide && self.text_share(&m.bbox, &[Role::Body, Role::Heading, Role::Other, Role::Table]) > 0.2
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
            if share > BACKGROUND || is_frame && (share > 0.7 || self.is_band(b)) || self.holds_text(mark) {
                continue;
            }
            // The banner of a slide, from side to side along its edge.
            let is_at_edge = b[1] < 2.0 || b[3] > self.size[1] - 2.0;
            if mark.is_image && width(b) > 0.98 * self.size[0] && height(b) < 0.25 * self.size[1] && is_at_edge {
                continue;
            }
            // The blurred shadow of a line of text is an image, too.
            if mark.is_image && self.text_share(b, &TEXT) > 0.3 {
                continue;
            }
            let (short, long) = (width(b).min(height(b)), width(b).max(height(b)));
            let is_rule = !mark.is_image
                && !mark.is_slanted
                && (short <= 3.0 && long >= 8.0 || short <= 8.0 && long >= 20.0 * short);
            out.push((mark, if is_rule { Shape::Rule } else { Shape::Area }));
        }
        // The lines of arrows join what they connect.
        let all: Vec<&Mark> = out.iter().map(|m| m.0).collect();
        let lines: Vec<*const Mark> = arrows(&all).into_iter().map(|a| std::ptr::from_ref(a.1)).collect();
        for (mark, shape) in &mut out {
            if lines.contains(&std::ptr::from_ref(*mark)) {
                *shape = Shape::Area;
            }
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
        for chart in bar_charts(&areas) {
            for y in span(&chart, 1, h) {
                grid.row_mut(y)[span(&chart, 0, w)].fill(true);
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
        let captions = self.captions();
        let parts = members.iter().flat_map(|m| separate_photos(m)).flat_map(|m| separate_named(&m, &captions));
        parts.filter_map(|m| self.cluster(&m)).collect()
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
        // A curve may be flat in its plot.
        let fills = |b: &Box4| {
            let (across, down) = (width(b) / width(&bbox), height(b) / height(&bbox));
            across.min(down) >= 0.35 && across.max(down) >= 0.5
        };
        let has_text = self.text_share(&bbox, &[Role::Body]) > 0.3;
        let is_box = |m: &&&Mark| !m.is_image && !m.is_slanted && width(&m.bbox) >= 24.0 && height(&m.bbox) >= 10.0;
        let has_bars = !bar_charts(marks).is_empty();
        let is_chart = marks.iter().filter(|m| m.is_connector).count() >= 2 && marks.iter().filter(is_box).count() >= 2;
        let has_points = has_points(marks) && width(&bbox).min(height(&bbox)) >= 40.0;
        // Boxes with arrows between them.
        let mut boxes: Vec<[i64; 4]> = Vec::new();
        for m in
            marks.iter().filter(|m| !m.is_image && !m.is_slanted && width(&m.bbox) >= 14.0 && height(&m.bbox) >= 8.0)
        {
            let key = m.bbox.map(|v| (v / 2.0).round() as i64);
            if !boxes.iter().any(|b| b.iter().zip(&key).all(|(a, b)| (a - b).abs() <= 1)) {
                boxes.push(key);
            }
        }
        let has_arrows = boxes.len() >= 2 && arrows(marks).len() >= 2;
        let is_chart = is_chart || has_arrows;
        let is_lettering = is_lettering && !has_points;
        let is_drawn =
            !is_lettering && !has_text && (has_points || is_chart || has_bars || drawn.is_some_and(|d| fills(&d)));
        // Icons in the cells of a table.
        let largest =
            marks.iter().filter(|m| m.is_slanted).map(|m| width(&m.bbox).max(height(&m.bbox))).fold(0.0, f64::max);
        let has_cells = self.text_share(&bbox, &[Role::Table]) > 0.1;
        let has_images = image_area >= 0.25 * area(&bbox);
        let is_table = has_cells
            && !has_bars
            && !has_arrows
            && !has_points
            && !has_images
            && largest < 0.2 * width(&bbox).max(height(&bbox));
        let is_image = image_area >= 0.5 * area(&bbox);
        Some(Cluster { bbox, is_figure: is_drawn || has_images, is_image, is_table })
    }

    /// Whether text of the document's own flow is in a box, and not in one of
    /// the clusters.
    fn has_flow(&self, b: &Box4, clusters: &[&Cluster]) -> bool {
        self.lines.iter().any(|l| {
            !l.role.is_loose() && inside(&l.bbox, b) > 0.5 && !clusters.iter().any(|c| inside(&l.bbox, &c.bbox) > 0.8)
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
        // The title of a chart follows its number.
        let mut titled = *caption;
        for _ in 0..if is_above { 0 } else { 3 } {
            let follows = |l: &&Line| {
                let is_next =
                    (-3.0..6.0).contains(&(l.bbox[1] - titled[3])) && matches!(l.role, Role::Body | Role::Heading);
                is_next && common(span(&l.bbox), span(&titled)) > 0.0
            };
            let Some(line) = self.lines.iter().find(follows) else { break };
            titled = union(&titled, &line.bbox);
        }
        let caption = &titled;
        // A narrow caption stands below the middle of its figure.
        let near = |l: &&Line| l.role == Role::Body && common(span(&l.bbox), span(caption)) >= 0.5 * width(caption);
        let column = hull(self.lines.iter().filter(near).map(|l| &l.bbox)).map_or(span(caption), |b| span(&b));
        let level = |b: &Box4| b[1] < caption[3] + 20.0 && b[3] > caption[1] - 20.0 && inside(b, caption) < 0.9;
        let has_other = self.captions().iter().any(|c| level(&c.1) && common(span(&c.1), column) > 0.0);
        let is_beside = |b: &Box4| {
            common(span(b), span(caption)) >= 0.5 * width(b).min(width(caption))
                || !has_other && common(span(b), column) >= 0.9 * width(b)
        };
        let in_cluster = |l: &Line| clusters.iter().any(|c| inside(&l.bbox, &c.bbox) > 0.8);
        let limits = self.lines.iter().filter(|l| !l.role.is_loose() && inside(&l.bbox, caption) < 0.9);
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

    /// Adds the lines of a drawing with a caption that lie a little apart.
    fn add_rules(&self, bbox: Box4, caption: &Box4, rules: &[&Mark]) -> Box4 {
        let mut out = bbox;
        for _ in 0..6 {
            let before = out;
            for rule in rules {
                let wider = union(&out, &rule.bbox);
                let is_near = gap(&rule.bbox, &out) < 24.0 && width(&rule.bbox) <= width(&out) + 10.0;
                if is_near && gap(&wider, caption) > 0.0 && !self.adds_flow(&out, &wider) {
                    out = wider;
                }
            }
            if out == before {
                break;
            }
        }
        out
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
    fn complete(&self, bbox: Box4, rules: &[&Mark], caption: Option<&Box4>) -> Box4 {
        let mut out = bbox;
        // All that is between a figure and its caption.
        if let Some(c) = caption {
            let is_between = |b: &Box4| {
                let is_there = if c[1] >= bbox[3] {
                    b[1] >= bbox[3] - 3.0 && b[3] <= c[1] + 3.0
                } else {
                    b[1] >= c[3] - 3.0 && b[3] <= bbox[1] + 3.0
                };
                is_there && common((b[0], b[2]), (bbox[0], bbox[2])) > 0.5 * width(b)
            };
            for line in self.lines.iter().filter(|l| l.role == Role::Label && is_between(&l.bbox)) {
                let wider = union(&out, &line.bbox);
                if !self.adds_flow(&out, &wider) {
                    out = wider;
                }
            }
        }
        for _ in 0..6 {
            let before = out;
            let labels = self.lines.iter().filter(|l| l.role == Role::Label).map(|l| &l.bbox);
            for label in labels {
                let wider = union(&out, label);
                if gap(label, &out) > 10.0 || inside(label, &out) > 0.99 || self.adds_flow(&out, &wider) {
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
        let flow = self.lines.iter().filter(|l| !l.role.is_loose());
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
        let is_over = |b: &Box4, c: &Cluster| shared(b, &c.bbox) > 0.2 * area(b);
        let is_axis = |b: &Box4, c: &Cluster| {
            let is_beside = common((b[0], b[2]), (c.bbox[0], c.bbox[2])) > 0.8 * width(&c.bbox);
            is_beside && gap(b, &c.bbox) < 12.0 && height(b) < 0.5 * height(&c.bbox)
        };
        // The layout takes a chart with rows of numbers for a table; a caption
        // knows better.
        let captions = self.captions();
        let is_named = |b: &Box4| {
            captions.iter().any(|c| gap(&c.1, b) < 45.0 && common((c.1[0], c.1[2]), (b[0], b[2])) > 0.5 * width(&c.1))
                && clusters.iter().filter(|c| inside(&c.bbox, b) > 0.5).count() >= 5
        };
        for line in &mut self.lines {
            line.role = match line.role {
                Role::Table if is_named(&tables[&line.block]) => Role::Label,
                Role::Table
                    if drawings().any(|c| is_over(&tables[&line.block], c) || is_axis(&tables[&line.block], c)) =>
                {
                    Role::Label
                }
                Role::Table => Role::Other,
                Role::Body
                    if line.words <= 6
                        && drawings().any(|c| !c.is_image && inside(&line.bbox, &grow(&c.bbox, 3.0)) > 0.3) =>
                {
                    Role::Label
                }
                Role::Heading if drawings().any(|c| !c.is_image && inside(&line.bbox, &c.bbox) > 0.3) => Role::Label,
                role => role,
            };
        }
    }

    /// Text that was joined to one line over a tall part of the page is no
    /// line of a paragraph, but the labels of a drawing.
    fn settle_tall_lines(&mut self) {
        let mut heights: Vec<f64> = self.lines.iter().map(|l| height(&l.bbox)).collect();
        heights.sort_by(f64::total_cmp);
        let Some(usual) = heights.get(heights.len() / 2).copied() else { return };
        for line in self.lines.iter_mut().filter(|l| l.role == Role::Body && l.words > 1) {
            if height(&line.bbox) > 4.0 * usual && width(&line.bbox) > height(&line.bbox) {
                line.role = Role::Joined;
            }
        }
    }

    /// What stands between a figure and the caption below it are its labels,
    /// whatever the layout took them for.
    fn settle_zones(&mut self, clusters: &[Cluster]) {
        let span = |b: &Box4| (b[0], b[2]);
        // Lines and words of the longest line in each block.
        let mut blocks: HashMap<usize, (usize, usize)> = HashMap::new();
        for line in &self.lines {
            let own = blocks.entry(line.block).or_default();
            *own = (own.0 + usize::from(line.words >= 5), own.1.max(line.words));
        }
        let names: Vec<Box4> = self.lines.iter().filter(|l| l.role == Role::TableName).map(|l| l.bbox).collect();
        let mut tables: HashMap<usize, Box4> = HashMap::new();
        for line in self.lines.iter().filter(|l| l.role == Role::Table) {
            tables.entry(line.block).and_modify(|b| *b = union(b, &line.bbox)).or_insert(line.bbox);
        }
        let captions = self.captions();
        for (block, caption) in &captions {
            let level = |c: &(usize, Box4)| c.0 != *block && common((c.1[1], c.1[3]), (caption[1], caption[3])) > 0.0;
            let mut column = span(caption);
            if !captions.iter().any(level) {
                for c in clusters.iter().filter(|c| c.bbox[3] <= caption[1] + 6.0 && caption[1] - c.bbox[3] < 60.0) {
                    if common(span(&c.bbox), column) > 0.0 {
                        column = (column.0.min(c.bbox[0]), column.1.max(c.bbox[2]));
                    }
                }
            }
            let is_flow = |l: &Line| match l.role {
                Role::Label | Role::Joined => false,
                Role::Table => {
                    let b = &tables[&l.block];
                    names
                        .iter()
                        .any(|n| gap(n, b) < 30.0 && common(span(n), span(b)) > 0.0 && gap(n, b) <= gap(caption, b))
                }
                Role::Body => {
                    let (long, most) = blocks[&l.block];
                    long >= 2 || most >= 8
                }
                Role::Other => l.words > 8 || l.bbox[1] < 0.1 * self.size[1],
                Role::Heading => !clusters.iter().any(|c| c.is_figure && inside(&l.bbox, &c.bbox) > 0.5),
                Role::Caption | Role::TableName => true,
            };
            let is_here = |l: &&Line| l.bbox[3] <= caption[1] + 3.0 && common(span(&l.bbox), column) > 0.0;
            let top = self.lines.iter().filter(is_here).filter(|l| is_flow(l)).map(|l| l.bbox[3]).fold(0.0, f64::max);
            let is_part = |c: &&Cluster| {
                let middle = (c.bbox[1] + c.bbox[3]) / 2.0;
                middle > top && c.bbox[3] <= caption[1] + 6.0 && common(span(&c.bbox), column) > 0.5 * width(&c.bbox)
            };
            let Some(drawn) = hull(clusters.iter().filter(is_part).map(|c| &c.bbox)) else { continue };
            if width(&drawn) < 24.0 || height(&drawn) < 12.0 {
                continue;
            }
            for line in &mut self.lines {
                let b = &line.bbox;
                let is_own = b[1] >= top - 1.0 && b[3] <= caption[1] + 3.0 && b[3] > drawn[1] - 30.0;
                if is_own
                    && common(span(b), column) > 0.0
                    && matches!(line.role, Role::Table | Role::Body | Role::Other)
                {
                    line.role = Role::Label;
                }
            }
        }
    }

    pub fn figures(mut self) -> Vec<Figure> {
        if self.ink.is_some() {
            return self.scan_figures();
        }
        self.settle_tall_lines();
        let visible: Vec<(Mark, Shape)> = self.visible().into_iter().map(|(m, s)| (m.clone(), s)).collect();
        let marks: Vec<(&Mark, Shape)> = visible.iter().map(|(m, s)| (m, *s)).collect();
        let rules: Vec<&Mark> = marks.iter().filter(|m| m.1 == Shape::Rule).map(|m| m.0).collect();
        let mut clusters = self.clusters(&marks);
        self.settle_zones(&clusters);
        self.settle_labels(&clusters);
        let mut out: Vec<Figure> = Vec::new();
        let is_large = |b: &Box4| width(b) >= 24.0 && height(b) >= 24.0;
        // A caption also names a strip of small pictures.
        let is_strip = |b: &Box4| width(b).min(height(b)) >= 12.0 && width(b).max(height(b)) >= 48.0;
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
                    let near = |i: &usize| {
                        let b = self.add_rules(clusters[*i].bbox, &caption, &rules);
                        gap(&b, &caption) < 40.0
                    };
                    if !found.iter().any(|i| clusters[*i].is_figure) && found.len() < 5 && !found.iter().any(near) {
                        found.clear();
                    }
                }
            }
            self.add_panels(&mut found, &clusters, &owned);
            let parts: Vec<Cluster> = found.iter().map(|i| clusters[*i].clone()).collect();
            let Some(bbox) = hull(parts.iter().map(|c| &c.bbox)) else { continue };
            let bbox = if around.is_none() { self.add_rules(bbox, &caption, &rules) } else { bbox };
            if !is_large(&bbox) && !is_strip(&bbox) {
                continue;
            }
            clusters.retain(|c| inside(&c.bbox, &bbox) < 0.8);
            let is_image = parts.iter().all(|c| c.is_image);
            out.push(Figure {
                bbox: self.complete(bbox, &rules, Some(&caption)),
                is_image,
                caption: Some(block),
                labels: Vec::new(),
            });
        }
        self.join_drawings(&mut clusters);
        let least = 0.0023 * self.area();
        for cluster in clusters.iter().filter(|c| c.is_figure && !c.is_table && is_large(&c.bbox)) {
            let b = &cluster.bbox;
            let is_strip = width(b) > 12.0 * height(b) || height(b) > 12.0 * width(b);
            if area(b) < least || is_strip || out.iter().any(|f| inside(b, &f.bbox) > 0.5) {
                continue;
            }
            // An image without a caption has its labels in it.
            let bbox = if cluster.is_image { *b } else { self.complete(*b, &rules, None) };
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
            let is_label = |l: &Line| l.role.is_loose() && inside(&l.bbox, &figure.bbox) > 0.7;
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
                    && width(&a.bbox).max(height(&a.bbox)) >= reach / 2.0
                    && (touches(&a.bbox, &b.bbox) || !a.is_image && !b.is_image && gap(&a.bbox, &b.bbox) <= reach)
                    && area(&joined) < 0.7 * self.area()
                    && !self.has_flow(&joined, &[a, b])
            });
            match partner {
                Some(j) => {
                    let other = clusters[j].clone();
                    let own = &mut clusters[i];
                    own.is_image &= other.is_image;
                    own.is_table &= other.is_table;
                    own.bbox = union(&own.bbox, &other.bbox);
                    clusters.remove(j);
                    i = 0;
                }
                None => i += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [f64; 2] = [600.0, 800.0];

    fn curve(bbox: Box4) -> Mark {
        Mark {
            bbox,
            is_image: false,
            fill: None,
            stroke: Some([200, 0, 0, 255]),
            is_slanted: true,
            is_connector: false,
            texts_after: [0; 2],
        }
    }

    fn frame(bbox: Box4) -> Mark {
        Mark { is_slanted: false, ..curve(bbox) }
    }

    fn photo(bbox: Box4) -> Mark {
        Mark { is_image: true, is_slanted: false, stroke: None, ..curve(bbox) }
    }

    fn line(bbox: Box4, role: Role, block: usize) -> Line {
        Line {
            bbox,
            role,
            words: if role == Role::Label { 1 } else { 12 },
            long_words: if role == Role::Label { 1 } else { 8 },
            block,
        }
    }

    fn found(marks: Vec<Mark>, lines: Vec<Line>) -> Vec<Figure> {
        Page { lines, ..Page::new(SIZE, marks) }.figures()
    }

    #[test]
    fn a_plot_keeps_its_labels() {
        let lines = vec![
            line([60.0, 60.0, 540.0, 72.0], Role::Body, 0),
            line([92.0, 150.0, 98.0, 160.0], Role::Label, 1),
            line([180.0, 303.0, 220.0, 313.0], Role::Label, 2),
            line([60.0, 330.0, 540.0, 342.0], Role::Caption, 3),
        ];
        let figures = found(vec![frame([100.0, 100.0, 300.0, 300.0]), curve([105.0, 110.0, 295.0, 290.0])], lines);
        assert_eq!(figures.len(), 1);
        assert_eq!((figures[0].labels.clone(), figures[0].caption), (vec![1, 2], Some(3)));
        let [left, top, right, bottom] = figures[0].bbox;
        assert!(left <= 92.0 && top > 72.0 && right < 310.0 && (313.0..330.0).contains(&bottom));
    }

    #[test]
    fn a_caption_joins_the_panels() {
        let marks = vec![curve([80.0, 100.0, 280.0, 250.0]), curve([330.0, 100.0, 530.0, 250.0])];
        let figures = found(marks, vec![line([60.0, 270.0, 540.0, 282.0], Role::Caption, 0)]);
        assert_eq!(figures.len(), 1);
        assert_eq!(figures[0].bbox, [80.0, 100.0, 530.0, 250.0]);
    }

    #[test]
    fn neighbours_with_a_caption_each_stay_apart() {
        let marks = vec![photo([80.0, 100.0, 290.0, 250.0]), photo([293.0, 100.0, 500.0, 250.0])];
        let captions = vec![
            line([90.0, 260.0, 280.0, 272.0], Role::Caption, 0),
            line([300.0, 260.0, 490.0, 272.0], Role::Caption, 1),
        ];
        let boxes: Vec<_> = found(marks, captions).iter().map(|f| (f.caption, f.bbox)).collect();
        assert_eq!(boxes, [(Some(0), [80.0, 100.0, 290.0, 250.0]), (Some(1), [293.0, 100.0, 500.0, 250.0])]);
    }

    #[test]
    fn boxes_with_arrows_are_a_figure() {
        let head = |x: f64| Mark { fill: Some([0, 0, 0, 255]), ..curve([x, 122.0, x + 6.0, 128.0]) };
        let shaft = |x: f64| frame([x, 124.8, x + 34.0, 125.2]);
        let boxes = || [100.0, 200.0, 300.0].map(|x| frame([x, 105.0, x + 60.0, 145.0]));
        let drawn: Vec<Mark> =
            boxes().into_iter().chain([shaft(160.0), head(194.0), shaft(260.0), head(294.0)]).collect();
        let figures = found(drawn, Vec::new());
        assert_eq!(figures.iter().map(|f| f.bbox).collect::<Vec<_>>(), [[100.0, 105.0, 360.0, 145.0]]);
        assert_eq!(found(boxes().to_vec(), Vec::new()), []);
    }

    #[test]
    fn points_are_a_plot() {
        let point = |i: usize| {
            let (x, y) = (100.0 + 10.0 * i as f64, 100.0 + (i * 37 % 100) as f64);
            Mark { fill: Some([200, 0, 0, 255]), ..curve([x, y, x + 4.0, y + 4.0]) }
        };
        let axes = frame([95.0, 95.0, 320.0, 210.0]);
        assert_eq!(found((0..20).map(point).chain([axes.clone()]).collect(), Vec::new()).len(), 1);
        assert_eq!(found(vec![axes], Vec::new()), []);
    }

    #[test]
    fn text_between_a_figure_and_its_caption_is_a_label() {
        let short = Line { words: 3, long_words: 2, ..line([120.0, 262.0, 260.0, 272.0], Role::Body, 1) };
        let caption = line([80.0, 290.0, 400.0, 302.0], Role::Caption, 2);
        let figures = found(vec![curve([80.0, 100.0, 400.0, 250.0])], vec![short, caption]);
        assert_eq!((figures[0].labels.clone(), figures[0].bbox[3]), (vec![0], 272.0));
    }

    #[test]
    fn frames_rules_icons_and_scans_are_no_figures() {
        let rules = [100.0, 120.0, 140.0].map(|y| frame([60.0, y, 540.0, y + 0.5]));
        assert_eq!(found(rules.to_vec(), Vec::new()), []);
        assert_eq!(found(vec![photo([60.0, 60.0, 76.0, 76.0])], Vec::new()), []);
        assert_eq!(found(vec![photo([0.0, 0.0, 600.0, 800.0])], Vec::new()), []);
        let text =
            (0..12).map(|i| 105.0 + 14.0 * f64::from(i)).map(|y| line([65.0, y, 535.0, y + 12.0], Role::Body, 0));
        assert_eq!(found(vec![frame([60.0, 100.0, 540.0, 280.0])], text.collect()), []);
    }

    #[test]
    fn a_photo_needs_no_caption() {
        let figures = found(vec![photo([100.0, 100.0, 300.0, 250.0])], Vec::new());
        assert_eq!(
            figures.iter().map(|f| (f.bbox, f.is_image)).collect::<Vec<_>>(),
            [([100.0, 100.0, 300.0, 250.0], true)]
        );
    }

    #[test]
    fn logos_in_the_margins_repeat() {
        let page = || Page::new(SIZE, vec![photo([40.0, 20.0, 140.0, 60.0]), photo([100.0, 200.0, 500.0, 600.0])]);
        let mut pages = [page(), page()];
        drop_repeated(&mut pages);
        assert!(pages.iter().all(|p| p.marks.len() == 1 && p.marks[0].bbox[1] == 200.0));
        let mut one = [page()];
        drop_repeated(&mut one);
        assert_eq!(one[0].marks.len(), 2);
    }

    #[test]
    fn strips_make_a_scan() {
        let strips =
            |from: usize| (from..4).map(|i| 200.0 * i as f64).map(|y| photo([0.0, y, 600.0, y + 200.0])).collect();
        assert!(Page::new(SIZE, strips(0)).is_scan());
        assert!(!Page::new(SIZE, strips(1)).is_scan());
        // A slide with a picture as its background.
        let slide = Mark { texts_after: [1, 0], ..photo([0.0, 0.0, 600.0, 800.0]) };
        assert!(!Page::new(SIZE, vec![slide]).is_scan());
    }
}
