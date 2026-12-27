use std::f64::consts::PI;

use crate::chars::{PageChars, deduplicate_chars, get_chars, page_dimensions};
use crate::schema::{Bbox, Block, Char, Line, Page, Span};
use pdfium::{Document, Result};
use pyext::{category, is_alnum, is_digit, median, strip};

/// Largest value, its index, and the runner-up.
fn top2(values: &[f64]) -> (f64, usize, f64) {
    let (mut max1, mut max2, mut index) = (f64::NEG_INFINITY, f64::NEG_INFINITY, usize::MAX);
    for (i, &v) in values.iter().enumerate() {
        if v > max1 {
            max2 = max1;
            max1 = v;
            index = i;
        } else if v > max2 {
            max2 = v;
        }
    }
    (max1, index, max2)
}

fn bottom2(values: &[f64]) -> (f64, usize, f64) {
    let (mut min1, mut min2, mut index) = (f64::INFINITY, f64::INFINITY, usize::MAX);
    for (i, &v) in values.iter().enumerate() {
        if v < min1 {
            min2 = min1;
            min1 = v;
            index = i;
        } else if v < min2 {
            min2 = v;
        }
    }
    (min1, index, min2)
}

fn max1(x: f64) -> f64 {
    if x > 1.0 { x } else { 1.0 }
}

fn assign_scripts(lines: &mut [Line], height_threshold: f64, line_distance_threshold: f64) {
    for line in lines {
        let n = line.spans.len();
        if n < 2 {
            continue;
        }
        let line_height = line.bbox.height();
        if line_height > line.bbox.width() {
            continue; // vertical
        }
        let heights: Vec<f64> = line.spans.iter().map(|s| s.bbox.height()).collect();
        let tops: Vec<f64> = line.spans.iter().map(|s| s.bbox.0[1]).collect();
        let bottoms: Vec<f64> = line.spans.iter().map(|s| s.bbox.0[3]).collect();
        let v_above: Vec<f64> = (0..n).map(|i| tops[i] - heights[i] * line_distance_threshold).collect();
        let v_below: Vec<f64> = (0..n).map(|i| bottoms[i] + heights[i] * line_distance_threshold).collect();
        let blank: Vec<bool> = line.spans.iter().map(|s| strip(&s.text).is_empty()).collect();
        let (above1, above_index, above2) = top2(&v_above);
        let (below1, below_index, below2) = bottom2(&v_below);

        for i in 0..n {
            let is_first = i == 0 || blank[i - 1];
            let is_last = i == n - 1 || blank[i + 1];
            let height = heights[i];
            let (top, bottom) = (tops[i], bottoms[i]);

            let small_in_line = height / max1(line_height) <= height_threshold;
            let small_next = is_last || height / max1(heights[i + 1]) <= height_threshold;
            let small_prev = is_first || height / max1(heights[i - 1]) <= height_threshold;

            let above = top < if i == above_index { above2 } else { above1 };
            let prev_above = is_first || top < tops[i - 1];
            let next_above = is_last || top < tops[i + 1];
            let below = bottom > if i == below_index { below2 } else { below1 };
            let prev_below = is_first || bottom > bottoms[i - 1];
            let next_below = is_last || bottom > bottoms[i + 1];

            let text = strip(&line.spans[i].text);
            let mut chars = text.chars();
            let single = match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            };
            let text_okay = (single.is_some() || (!text.is_empty() && text.chars().all(is_digit)))
                && ((!text.is_empty() && text.chars().all(is_alnum)) || single.is_some_and(|c| category(c) == "Sm"));

            let common = (small_prev || small_next) && small_in_line && text_okay;
            if common && (prev_above || next_above) && above {
                line.spans[i].superscript = true;
            } else if common && (prev_below || next_below) && below {
                line.spans[i].subscript = true;
            }
        }
    }
}

fn get_spans(chars: &PageChars, height_threshold: f64, distance_threshold: f64, need_chars: bool) -> Vec<Span> {
    let n = chars.codes.len();
    if n == 0 {
        return Vec::new();
    }
    let (boxes, codes) = (&chars.boxes, &chars.codes);
    let mut bounds = Vec::new();
    let mut start = 0;
    let mut bbox = Bbox(boxes[0]);
    for j in 1..n {
        let previous = codes[j - 1];
        let height = bbox.height();
        let c = boxes[j];
        if chars.font_ids[j] != chars.font_ids[start]
            || chars.rotations[j] != chars.rotations[start]
            || previous == '\u{2}'
            || previous == '\n'
            // likely a superscript: above the span, not full height, to its right
            || (c[1] < bbox.0[1] - height * distance_threshold
                && c[3] < height * height_threshold + bbox.0[1]
                && c[0] > bbox.0[2])
        {
            bounds.push((start, j, bbox));
            start = j;
            bbox = Bbox(c);
        } else {
            bbox.merge(&Bbox(c));
        }
    }
    bounds.push((start, n, bbox));

    bounds
        .into_iter()
        .map(|(start, end, bbox)| Span {
            bbox,
            text: codes[start..end].iter().collect(),
            font: chars.fonts[chars.font_ids[start]].clone(),
            rotation: chars.rotations[start],
            char_start_idx: chars.char_indices[start],
            char_end_idx: chars.char_indices[end - 1],
            url: Some(String::new()),
            superscript: false,
            subscript: false,
            chars: if need_chars {
                (start..end)
                    .map(|j| Char {
                        bbox: Bbox(boxes[j]),
                        char: codes[j],
                        rotation: chars.rotations[j],
                        font: chars.fonts[chars.font_ids[j]].clone(),
                        char_idx: chars.char_indices[j],
                    })
                    .collect()
            } else {
                Vec::new()
            },
            from_links: false,
        })
        .collect()
}

fn get_lines(spans: Vec<Span>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for span in spans {
        let breaks = match lines.last() {
            None => true,
            Some(line) => {
                let last_text = &line.spans.last().unwrap().text;
                last_text.ends_with(['\n', '\u{2}'])
                    || is_perpendicular(span.rotation, line.rotation)
                    // PDFium does not always inject a line break
                    || span.bbox.0[1] > line.bbox.0[3]
            }
        };
        if breaks {
            lines.push(Line { bbox: span.bbox, rotation: span.rotation, spans: vec![span] });
        } else {
            let line = lines.last_mut().unwrap();
            line.bbox.merge(&span.bbox);
            line.spans.push(span);
        }
    }
    lines
}

fn is_perpendicular(a: f64, b: f64) -> bool {
    if a == b {
        return false;
    }
    let diff = (a - b).abs() % (2.0 * PI);
    let diff = if 2.0 * PI - diff < diff { 2.0 * PI - diff } else { diff };
    (45f64 * (PI / 180.0)..=135f64 * (PI / 180.0)).contains(&diff)
}

fn get_blocks(lines: Vec<Line>) -> Vec<Block> {
    if lines.is_empty() {
        return Vec::new();
    }
    let gaps = |axis: usize| {
        let diffs: Vec<f64> =
            lines.windows(2).map(|w| (w[1].bbox.center()[axis] - w[0].bbox.center()[axis]).abs()).collect();
        let gap = if diffs.is_empty() { 0.0 } else { median(&diffs) };
        (if gap == 0.0 { 0.1 } else { gap }) * 1.5
    };
    let (allowed_x_gap, allowed_y_gap) = (gaps(0), gaps(1));

    let mut blocks: Vec<Block> = Vec::new();
    for line in lines {
        let Some(block) = blocks.last_mut() else {
            blocks.push(Block { bbox: line.bbox, lines: vec![line] });
            continue;
        };
        let last = &block.lines.last().unwrap().bbox;
        let (last_center, center) = (last.center(), line.bbox.center());
        let x_diff = (center[0] - last_center[0]).abs();
        let y_diff = (center[1] - last_center[1]).abs();
        let merge = (x_diff <= allowed_x_gap && y_diff <= allowed_y_gap)
            // a first line is usually indented, a last line can be short
            || (block.lines.len() == 1 && last.0[0] > line.bbox.0[0] && y_diff <= allowed_y_gap)
            || (last.0[2] > line.bbox.0[2] && y_diff <= allowed_y_gap)
            // continuation on the same baseline, such as inline math
            || (y_diff < allowed_y_gap * 0.2 && last.0[2] > line.bbox.0[0])
            || block.bbox.intersection_pct(&line.bbox) > 0.0;
        if merge {
            block.bbox.merge(&line.bbox);
            block.lines.push(line);
        } else {
            blocks.push(Block { bbox: line.bbox, lines: vec![line] });
        }
    }

    // One last pass over neighbours that overlap
    let mut merged: Vec<Block> = Vec::new();
    for block in blocks {
        match merged.last_mut() {
            Some(previous) if previous.bbox.intersection_pct(&block.bbox) > 0.0 => {
                previous.bbox.merge(&block.bbox);
                previous.lines.extend(block.lines);
            }
            _ => merged.push(block),
        }
    }
    merged
}

pub fn get_page(doc: &Document, index: usize, flatten: bool, quote_loosebox: bool, need_chars: bool) -> Result<Page> {
    let mut page = doc.page(index)?;
    if flatten {
        page.flatten()?;
        drop(page);
        page = doc.page(index)?;
    }
    let textpage = page.text_page()?;
    let bbox = page.bbox()?;
    let (width, height) = page_dimensions(&bbox);
    let rotation = page.rotation().unwrap_or(0);
    let chars = deduplicate_chars(get_chars(&textpage, &bbox, rotation, quote_loosebox)?);
    let mut lines = get_lines(get_spans(&chars, 0.7, 0.1, need_chars));
    assign_scripts(&mut lines, 0.7, 0.1);
    Ok(Page {
        page: index,
        bbox,
        width: width as i64,
        height: height as i64,
        rotation,
        blocks: get_blocks(lines),
        refs: Vec::new(),
    })
}
