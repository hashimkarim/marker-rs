use std::collections::HashMap;

use crate::chars::page_dimensions;
use crate::schema::{Bbox, Page, Reference, Span, py_max, py_min};
use pdfium::{Document, LinkTarget, Result};
use pyext::{pairwise_sum, round0};

struct Link {
    bbox: Bbox,
    dest_page: Option<i64>,
    dest_pos: Option<[f64; 2]>,
    url: Option<String>,
}

fn rect_to_scaled_bbox(rect: [f64; 4], page_bbox: &[f64; 4], rotation: i32) -> Bbox {
    let (width, height) = page_dimensions(page_bbox);
    let (cx_start, cx_end) = (rect[0] - page_bbox[0], rect[2] - page_bbox[0]);
    let (cy_start, cy_end) = (rect[1] - page_bbox[1], rect[3] - page_bbox[1]);
    let (ty_start, ty_end) = (height - cy_start, height - cy_end);
    Bbox(
        [py_min(cx_start, cx_end), py_min(ty_start, ty_end), py_max(cx_start, cx_end), py_max(ty_start, ty_end)]
            .map(round0),
    )
    .rotate(width, height, rotation)
}

fn get_links(doc: &Document, index: usize) -> Result<Vec<Link>> {
    let page = doc.page(index)?;
    let page_bbox = page.bbox()?;
    let rotation = page.rotation().unwrap_or(0);
    let links = page.links().into_iter().map(|link| {
        let r = link.rect;
        let rect = [r.left as f64, r.top as f64, r.right as f64, r.bottom as f64];
        let mut out =
            Link { bbox: rect_to_scaled_bbox(rect, &page_bbox, rotation), dest_page: None, dest_pos: None, url: None };
        match link.target {
            LinkTarget::None => {}
            LinkTarget::Uri(uri) => out.url = Some(uri),
            LinkTarget::Dest(dest) => {
                out.dest_page = Some(dest.page_index as i64);
                out.dest_pos = dest.position.map(|(x, y)| {
                    let b = rect_to_scaled_bbox([x - 1.0, y - 1.0, x + 1.0, y + 1.0], &page_bbox, rotation);
                    [b.0[0], b.0[1]]
                });
            }
        }
        out
    });
    Ok(links.collect())
}

#[derive(Default)]
struct PageReferences(HashMap<i64, Vec<Reference>>);

impl PageReferences {
    fn add(&mut self, page: i64, coord: [f64; 2]) -> &Reference {
        let refs = self.0.entry(page).or_default();
        let position = refs.iter().position(|r| r.coord == coord).unwrap_or_else(|| {
            refs.push(Reference { idx: refs.len(), page, coord: coord.to_vec() });
            refs.len() - 1
        });
        &refs[position]
    }
}

/// Attach links to the spans they overlap most, splitting those spans.
fn merge_links(page: &mut Page, doc: &Document, refs: &mut PageReferences) -> Result<()> {
    let mut links = get_links(doc, page.page)?;
    if links.is_empty() {
        return Ok(());
    }
    let span_bboxes: Vec<Bbox> =
        page.blocks.iter().flat_map(|b| &b.lines).flat_map(|l| &l.spans).map(|s| s.bbox).collect();
    let mut span_links: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, link) in links.iter_mut().enumerate() {
        let areas: Vec<f64> = span_bboxes.iter().map(|b| link.bbox.intersection_area(b)).collect();
        if pairwise_sum(&areas) == 0.0 {
            continue;
        }
        let mut best = 0;
        for (j, &area) in areas.iter().enumerate() {
            if area > areas[best] {
                best = j;
            }
        }
        if let Some(dest_page) = link.dest_page {
            let position = match link.dest_pos {
                Some(position) => position,
                // Without a position a link to the same page goes nowhere
                None if dest_page == page.page as i64 => continue,
                None => [0.0, 0.0],
            };
            link.url = Some(refs.add(dest_page, position).url());
        }
        span_links.entry(best).or_default().push(i);
    }

    let mut index = 0;
    for line in page.blocks.iter_mut().flat_map(|b| &mut b.lines) {
        let first = index;
        index += line.spans.len();
        if !(first..index).any(|i| span_links.contains_key(&i)) {
            continue;
        }
        let spans = std::mem::take(&mut line.spans);
        for (offset, span) in spans.into_iter().enumerate() {
            match span_links.get(&(first + offset)) {
                Some(ids) => line.spans.extend(reconstruct_spans(span, ids.iter().map(|&i| &links[i]))),
                None => line.spans.push(span),
            }
        }
    }
    Ok(())
}

fn reconstruct_spans<'a>(original: Span, links: impl Iterator<Item = &'a Link> + Clone) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for char in original.chars {
        // Zero-area characters are inflated for the intersection test only
        let hit = if char.bbox.area() > 0.0 { char.bbox } else { char.bbox.inflated() };
        let mut url = Some(String::new());
        let mut best = 0.0;
        for link in links.clone() {
            let area = link.bbox.intersection_area(&hit);
            if area > best {
                best = area;
                url = link.url.clone();
            }
        }
        match spans.last_mut() {
            Some(span) if span.url == url => {
                span.text.push(char.char);
                span.char_end_idx = char.char_idx;
                span.bbox.merge(&char.bbox);
                span.chars.push(char);
            }
            _ => spans.push(Span {
                bbox: char.bbox,
                text: char.char.to_string(),
                font: char.font.clone(),
                rotation: char.rotation,
                char_start_idx: char.char_idx,
                char_end_idx: char.char_idx,
                url,
                superscript: original.superscript,
                subscript: original.subscript,
                chars: vec![char],
                from_links: true,
            }),
        }
    }
    spans
}

pub fn add_links_and_refs(pages: &mut [Page], doc: &Document) -> Result<()> {
    let mut refs = PageReferences::default();
    for page in pages.iter_mut() {
        merge_links(page, doc, &mut refs)?;
    }
    for page in pages {
        page.refs = refs.0.get(&(page.page as i64)).cloned().unwrap_or_default();
    }
    Ok(())
}
