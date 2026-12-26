//! Links, their targets and bookmarks.

use std::rc::Rc;

use super::object::{Dict, Handle, Object, Pdf, indirect};
use crate::boxes::{BoxRef, Kind};
use crate::css::property::Property as P;
use crate::css::style::link_types;
use crate::layout::percent::percentage;
use crate::matrix::Matrix;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkKind {
    Internal,
    External,
    Attachment,
}

/// What can be linked on a page and from it.
#[derive(Default)]
pub struct Marks {
    pub anchors: Vec<(Rc<str>, (f64, f64))>,
    /// Targets and corners of rectangles.
    pub links: Vec<(LinkKind, Rc<str>, [f64; 4])>,
    pub bookmarks: Vec<Mark>,
}

/// The level, the label and the position of a bookmark, and whether it is
/// open.
pub type Mark = (i64, Rc<str>, (f64, f64), bool);

fn transformation(new: &BoxRef) -> Option<Matrix> {
    let functions = new.get(P::Transform);
    if functions.items().is_empty() || new.is_kind(Kind::Inline) {
        return None;
    }
    let (width, height) = (new.border_width(), new.border_height());
    let origin = new.get(P::TransformOrigin);
    let x = new.border_box_x() + percentage(origin.at(0), width);
    let y = new.border_box_y() + percentage(origin.at(1), height);
    let mut matrix = Matrix::translation(x, y);
    for function in functions.items() {
        let args = function.at(1);
        let number = |i: usize| args.at(i).num();
        let step = match function.at(0).text() {
            "scale" => Matrix::scale(number(0), number(1)),
            "rotate" => Matrix::rotation(args.num()),
            "translate" => Matrix::translation(percentage(args.at(0), width), percentage(args.at(1), height)),
            "skew" => Matrix::new([1.0, number(1).tan(), number(0).tan(), 1.0, 0.0, 0.0]),
            _ => Matrix::new(std::array::from_fn(number)),
        };
        matrix = step.then(&matrix);
    }
    Some(Matrix::translation(-x, -y).then(&matrix))
}

/// The corners of the smallest rectangle around a transformed one.
fn bounds(matrix: Option<Matrix>, [x, y, width, height]: [f64; 4]) -> [f64; 4] {
    let Some(matrix) = matrix else { return [x, y, x + width, y + height] };
    let points = [(x, y), (x + width, y), (x, y + height), (x + width, y + height)].map(|(x, y)| matrix.point(x, y));
    let of = |get: fn(&(f64, f64)) -> f64, pick: fn(f64, f64) -> f64| points.iter().map(get).reduce(pick);
    [
        of(|p| p.0, f64::min).unwrap_or(x),
        of(|p| p.1, f64::min).unwrap_or(y),
        of(|p| p.0, f64::max).unwrap_or(x),
        of(|p| p.1, f64::max).unwrap_or(y),
    ]
}

impl Marks {
    /// Finds everything in a box, and how boxes are transformed.
    pub fn gather(&mut self, new: &BoxRef, outer: Option<Matrix>) {
        let own = transformation(new);
        new.transformation.set(own);
        let matrix = match (own, outer) {
            (Some(own), Some(outer)) => Some(own.then(&outer)),
            (own, outer) => own.or(outer),
        };
        let label = new.bookmark_label.borrow().clone().filter(|label| !label.is_empty());
        let level = new.get(P::BookmarkLevel).as_int().filter(|level| *level != 0);
        let link = new.get(P::Link);
        let has_link = link.at(0).is("url") && !new.is_text() && !new.is_line();
        let anchor = new.get(P::Anchor);
        let anchor = anchor
            .as_word()
            .filter(|name| !name.is_empty() && !self.anchors.iter().any(|(known, _)| **known == **name));
        let area = new.hit_area();
        if has_link {
            let target = link.at(1);
            let is_attachment = || {
                let style = new.style();
                let dom = &style.context.dom;
                new.element
                    .is_some_and(|id| dom.tag(id) == "a" && link_types(dom, id).iter().any(|link| link == "attachment"))
            };
            let kind = match target.at(0).text() {
                "internal" => LinkKind::Internal,
                _ if is_attachment() => LinkKind::Attachment,
                _ => LinkKind::External,
            };
            self.links.push((kind, target.at(1).text().into(), bounds(matrix, area)));
        }
        let point = matrix.map_or((area[0], area[1]), |matrix| matrix.point(area[0], area[1]));
        if let (Some(level), Some(label)) = (level, &label) {
            self.bookmarks.push((level, label.clone(), point, new.is(P::BookmarkState, "open")));
        }
        if let Some(name) = anchor {
            // The reference moves an anchor with a bookmark twice.
            let point = match matrix {
                Some(matrix) if level.is_some() && label.is_some() => matrix.point(point.0, point.1),
                _ => point,
            };
            self.anchors.push((name.into(), point));
        }
        for child in new.all_children() {
            self.gather(&child, matrix);
        }
    }
}

/// Adds the links of a page to it.
pub fn add_links(pdf: &mut Pdf, page: &Handle, links: &[(LinkKind, Rc<str>, [f64; 4])], matrix: &Matrix) {
    let mut added: Vec<Object> = Vec::new();
    for (kind, target, [x1, y1, x2, y2]) in links {
        let ((x1, y1), (x2, y2)) = (matrix.point(*x1, *y1), matrix.point(*x2, *y2));
        let mut dict = Dict::new([
            ("Type", "/Annot".into()),
            ("Subtype", "/Link".into()),
            ("Rect", [x1, y1, x2, y2].into()),
            ("BS", Dict::new([("W", 0usize.into())]).into()),
        ]);
        let target = Object::Text(target.to_string());
        match kind {
            LinkKind::Internal => dict.set("Dest", target),
            LinkKind::External => {
                let action = [("Type", "/Action".into()), ("S", "/URI".into()), ("URI", target)];
                dict.set("A", Dict::new(action));
            }
            // Only files in the page itself could be attached.
            LinkKind::Attachment => continue,
        }
        let link = indirect(dict);
        pdf.add(&link);
        added.push((&link).into());
    }
    if !added.is_empty() {
        page.set("Annots", added);
    }
}

/// A bookmark with those below it.
pub struct Bookmark {
    label: Rc<str>,
    page: usize,
    point: (f64, f64),
    is_open: bool,
    children: Vec<Bookmark>,
}

/// Makes a tree of the bookmarks of all pages.
#[derive(Default)]
pub struct Outline {
    root: Vec<Bookmark>,
    /// Levels of headings that are missing between others.
    skipped: Vec<i64>,
    previous: i64,
}

impl Outline {
    pub fn add_page(&mut self, marks: &Marks, page: usize, matrix: &Matrix) {
        for (level, label, (x, y), is_open) in &marks.bookmarks {
            if *level > self.previous {
                self.skipped.push(level - self.previous - 1);
            } else {
                let mut reached = *level;
                while reached < self.previous {
                    reached += 1 + self.skipped.pop().unwrap_or(0);
                }
                if reached > self.previous {
                    self.skipped.push(reached - self.previous - 1);
                }
            }
            self.previous = *level;
            let depth = level - self.skipped.iter().sum::<i64>();
            let mut siblings = &mut self.root;
            for _ in 1..depth {
                if siblings.is_empty() {
                    break;
                }
                let last = siblings.len() - 1;
                siblings = &mut siblings[last].children;
            }
            let (point, label) = (matrix.point(*x, *y), label.clone());
            siblings.push(Bookmark { label, page, point, is_open: *is_open, children: Vec::new() });
        }
    }

    pub fn write(&self, pdf: &mut Pdf) {
        let (outlines, count) = add_bookmarks(pdf, &self.root, None);
        let (Some(first), Some(last)) = (outlines.first(), outlines.last()) else { return };
        let dict = indirect(Dict::new([
            ("Count", Object::Number(count as f64)),
            ("First", first.into()),
            ("Last", last.into()),
        ]));
        pdf.add(&dict);
        outlines.iter().for_each(|outline| outline.set("Parent", &dict));
        pdf.catalog.set("Outlines", &dict);
    }
}

/// Adds bookmarks, and counts those that can be seen.
fn add_bookmarks(pdf: &mut Pdf, bookmarks: &[Bookmark], parent: Option<&Handle>) -> (Vec<Handle>, i64) {
    let mut count = bookmarks.len() as i64;
    let mut outlines: Vec<Handle> = Vec::new();
    for bookmark in bookmarks {
        let (x, y) = bookmark.point;
        let destination: [Object; 5] =
            [(&pdf.pages[bookmark.page]).into(), "/XYZ".into(), x.into(), y.into(), 0usize.into()];
        let outline = indirect(Dict::new([
            ("Title", Object::Text(bookmark.label.to_string())),
            ("Dest", Object::Array(destination.to_vec())),
        ]));
        pdf.add(&outline);
        let (children, below) = add_bookmarks(pdf, &bookmark.children, Some(&outline));
        outline.set("Count", Object::Number(if bookmark.is_open { below } else { -below } as f64));
        if bookmark.is_open {
            count += below;
        }
        if let Some(previous) = outlines.last() {
            outline.set("Prev", previous);
            previous.set("Next", &outline);
        }
        if let (Some(first), Some(last)) = (children.first(), children.last()) {
            outline.set("First", first);
            outline.set("Last", last);
        }
        if let Some(parent) = parent {
            outline.set("Parent", parent);
        }
        outlines.push(outline);
    }
    (outlines, count)
}

/// A place on a page, as the names of the file say it.
pub fn destination(page: &Handle, (x, y): (f64, f64)) -> Object {
    let parts: [Object; 5] = [page.into(), "/XYZ".into(), x.into(), y.into(), 0usize.into()];
    Object::Array(parts.to_vec())
}
