//! Page images to blocks.

use std::borrow::Cow;

use imgops::Rgb;
use pyext::strip;

use crate::blank::is_blank_region;
use crate::client::{Answer, Prompt, Request};
use crate::parsers::{clean_block_html, parse_full_page_html, parse_layout};
use crate::prompts::{canonical, is_skipped, is_text};
use crate::{LOGGER, Manager, Polygon, Result, has_repeat_loop};

const SCALE: f64 = 1000.0;
/// Temperatures and `top_p` for pages that are read again as a whole.
const ROUNDS: [(f64, f64); 6] = [(0.2, 0.95), (0.4, 0.95), (0.6, 0.95), (0.8, 0.95), (0.8, 0.95), (0.8, 0.95)];

/// A block of a page's layout.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutBox {
    pub polygon: Polygon,
    /// In Surya's words, such as `SectionHeader`.
    pub label: String,
    /// The model's estimate of the tokens in the block.
    pub count: usize,
    pub confidence: f64,
}

/// The blocks of a page, in reading order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub boxes: Vec<LayoutBox>,
    pub error: bool,
}

/// A block as read.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockResult {
    pub polygon: Polygon,
    pub label: String,
    pub html: String,
    /// A block that is not read, such as a picture.
    pub skipped: bool,
    pub error: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageResult {
    pub blocks: Vec<BlockResult>,
}

fn rectangle([x0, y0, x1, y1]: [f64; 4]) -> Polygon {
    [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// A place in thousandths of an image, in pixels.
fn on_image(bbox: [f64; 4], image: &Rgb) -> [f64; 4] {
    let (w, h) = (image.w as f64, image.h as f64);
    [bbox[0] / SCALE * w, bbox[1] / SCALE * h, bbox[2] / SCALE * w, bbox[3] / SCALE * h]
}

/// A block's part of an image, with a little room around it.
fn crop_block(image: &Rgb, polygon: &Polygon) -> Rgb {
    const PAD: i64 = 4;
    let side = |axis: usize| {
        let low = polygon.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min) as i64;
        let high = polygon.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max) as i64;
        let size = [image.w, image.h][axis] as i64;
        ((low - PAD).max(0), (high + PAD).min(size))
    };
    let ((x0, x1), (y0, y1)) = (side(0), side(1));
    if x1 <= x0 || y1 <= y0 {
        return image.crop_padded(0, 0, 1, 1, [0; 3]);
    }
    image.crop(x0 as usize, y0 as usize, x1 as usize, y1 as usize)
}

fn layout_of(image: &Rgb, answer: &Answer) -> Layout {
    let failed = Layout { boxes: Vec::new(), error: true };
    if answer.error || answer.text.is_empty() {
        return failed;
    }
    let entries = match parse_layout(&answer.text) {
        Ok(entries) => entries,
        Err(e) => {
            let start: String = answer.text.chars().take(300).collect();
            LOGGER.warning(&format!("Layout parse failed: {e}; raw[:300]={start:?}"));
            return failed;
        }
    };
    let total = entries.len();
    let mut boxes = Vec::new();
    for entry in entries {
        let label = canonical(&entry.label);
        let bbox = on_image(entry.bbox, image);
        if is_text(label) {
            let [x0, y0, x1, y1] = bbox.map(|v| (v as i64).max(0));
            if x1 > x0 && y1 > y0 && is_blank_region(&image.crop_padded(x0, y0, x1, y1, [0; 3])) {
                continue;
            }
        }
        let confidence = answer.probability.unwrap_or(1.0);
        boxes.push(LayoutBox { polygon: rectangle(bbox), label: label.to_owned(), count: entry.count, confidence });
    }
    if boxes.len() < total {
        let dropped = total - boxes.len();
        LOGGER.info(&format!("dropped {dropped} text-labeled layout block(s) over blank/uniform regions"));
    }
    Layout { boxes, error: false }
}

/// The layout of pages.
pub fn layout(manager: &Manager, images: &[&Rgb]) -> Result<Vec<Layout>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let settings = manager.settings();
    let request = |image: &&'_ Rgb| Request {
        image: Cow::Owned((*image).clone()),
        prompt: Prompt::Layout,
        max_tokens: settings.max_tokens_layout,
        temperature: None,
        top_p: None,
        is_guided: settings.guided_layout,
    };
    let answers = manager.generate(&images.iter().map(request).collect::<Vec<_>>())?;
    Ok(images.iter().zip(&answers).map(|(image, answer)| layout_of(image, answer)).collect())
}

fn block_request(image: Rgb, count: usize, most: usize) -> Request<'static> {
    let max_tokens = (count + 100).max(64).min(most);
    let prompt = Prompt::Block;
    Request { image: Cow::Owned(image), prompt, max_tokens, temperature: None, top_p: None, is_guided: false }
}

/// Reads the blocks of the layouts one by one.
fn read_blocks(manager: &Manager, images: &[&Rgb], layouts: &[&Layout]) -> Result<Vec<PageResult>> {
    let most = manager.settings().max_tokens_block;
    let mut requests = Vec::new();
    for (image, layout) in images.iter().zip(layouts) {
        let read = layout.boxes.iter().filter(|b| !is_skipped(&b.label));
        requests.extend(read.map(|b| block_request(crop_block(image, &b.polygon), b.count, most)));
    }
    let mut answers = manager.generate(&requests)?.into_iter();
    let mut block = |b: &LayoutBox| {
        let skipped = is_skipped(&b.label);
        let (html, error) = match (!skipped).then(|| answers.next()).flatten() {
            Some(answer) if answer.error => (String::new(), true),
            // An answer that ends at the limit is not complete.
            Some(answer) => (clean_block_html(&answer.text), answer.finish.as_deref() == Some("length")),
            None => (String::new(), !skipped),
        };
        BlockResult { polygon: b.polygon, label: b.label.clone(), html, skipped, error }
    };
    Ok(layouts.iter().map(|l| PageResult { blocks: l.boxes.iter().map(&mut block).collect() }).collect())
}

/// Removes text that the model saw where the page is blank.
fn drop_blank(image: &Rgb, blocks: &mut Vec<BlockResult>) {
    let before = blocks.len();
    blocks.retain(|b| !is_text(&b.label) || b.skipped || !is_blank_region(&crop_block(image, &b.polygon)));
    if blocks.len() < before {
        LOGGER.info(&format!("dropped {} blank text block(s) from full-page OCR", before - blocks.len()));
    }
}

/// The blocks of a page from one answer, or nothing if the answer is no good.
fn page_of(image: &Rgb, answer: &Answer) -> Option<PageResult> {
    let is_finished = |reason: &str| answer.finish.as_deref() == Some(reason);
    if answer.error || is_finished("length") {
        return None;
    }
    if answer.text.is_empty() {
        return is_blank_region(image).then(PageResult::default);
    }
    if has_repeat_loop(&answer.text) {
        return None;
    }
    let parsed = parse_full_page_html(&answer.text);
    let is_cut = parsed.last().is_some_and(|b| b.truncated) && !is_finished("stop");
    if parsed.is_empty() && !is_blank_region(image) || is_cut {
        return None;
    }
    let block = |b: crate::FullPageBlock| {
        let label = canonical(&b.label).to_owned();
        let skipped = is_skipped(&label);
        let html = if skipped { String::new() } else { b.html };
        BlockResult { polygon: rectangle(on_image(b.bbox, image)), label, html, skipped, error: false }
    };
    let mut blocks = parsed.into_iter().map(block).collect();
    drop_blank(image, &mut blocks);
    Some(PageResult { blocks })
}

/// Reads whole pages; those that fail are read block by block.
fn read_pages(manager: &Manager, images: &[&Rgb], layouts: Option<&[Layout]>) -> Result<Vec<PageResult>> {
    let settings = manager.settings();
    let mut pages: Vec<Option<PageResult>> = vec![None; images.len()];
    let mut pending: Vec<usize> = (0..images.len()).collect();
    let more = if settings.full_page_regen { &ROUNDS[..] } else { &[] };
    let rounds = std::iter::once(None).chain(more.iter().map(Some));
    for (i, round) in rounds.enumerate() {
        if pending.is_empty() {
            break;
        }
        if i > 0 {
            LOGGER.info(&format!("regenerating {} full-page output(s) at higher temperature", pending.len()));
        }
        let request = |&i: &usize| Request {
            image: Cow::Borrowed(images[i]),
            prompt: Prompt::FullPage,
            max_tokens: settings.max_tokens_full_page,
            temperature: round.map(|r| r.0),
            top_p: round.map(|r| r.1),
            is_guided: false,
        };
        let answers = manager.generate(&pending.iter().map(request).collect::<Vec<_>>())?;
        for (&i, answer) in pending.iter().zip(&answers) {
            pages[i] = page_of(images[i], answer);
        }
        pending.retain(|&i| pages[i].is_none());
    }

    if !pending.is_empty() {
        let images: Vec<&Rgb> = pending.iter().map(|&i| images[i]).collect();
        let found;
        let layouts: Vec<&Layout> = match layouts {
            Some(layouts) => pending.iter().map(|&i| &layouts[i]).collect(),
            None => {
                LOGGER.info(&format!("running layout for {} page(s) requiring block-mode fallback", images.len()));
                found = layout(manager, &images)?;
                found.iter().collect()
            }
        };
        for (&i, page) in pending.iter().zip(read_blocks(manager, &images, &layouts)?) {
            pages[i] = Some(page);
        }
    }

    // Tables that came as plain text are read once more on their own.
    let mut again = Vec::new();
    let mut requests = Vec::new();
    for (i, page) in pages.iter().enumerate().filter(|(i, _)| !pending.contains(i)) {
        for (j, b) in page.iter().flat_map(|p| &p.blocks).enumerate() {
            let is_table = ["Table", "TableOfContents"].contains(&b.label.as_str());
            if is_table && !b.html.is_empty() && !b.html.to_lowercase().contains("<table") {
                again.push((i, j));
                requests.push(block_request(crop_block(images[i], &b.polygon), 1024, settings.max_tokens_block));
            }
        }
    }
    let mut pages: Vec<PageResult> = pages.into_iter().map(Option::unwrap_or_default).collect();
    if !requests.is_empty() {
        for ((i, j), answer) in again.into_iter().zip(manager.generate(&requests)?) {
            let html = if answer.error { String::new() } else { clean_block_html(&answer.text) };
            if !strip(&answer.text).is_empty() && !html.is_empty() {
                pages[i].blocks[j].html = html;
            }
        }
    }
    Ok(pages)
}

/// Reads page images: whole, or the blocks of `layouts` one by one. With
/// `full_page` the layouts are for the pages that cannot be read whole.
pub fn read(
    manager: &Manager,
    images: &[&Rgb],
    layouts: Option<&[Layout]>,
    full_page: bool,
) -> Result<Vec<PageResult>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    if full_page {
        return read_pages(manager, images, layouts);
    }
    match layouts {
        Some(layouts) => read_blocks(manager, images, &layouts.iter().collect::<Vec<_>>()),
        None => {
            let layouts = layout(manager, images)?;
            read_blocks(manager, images, &layouts.iter().collect::<Vec<_>>())
        }
    }
}
