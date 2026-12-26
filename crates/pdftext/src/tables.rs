use crate::postprocessing::sort_by_position;
use crate::schema::{Bbox, Page, py_max, py_min};
use pyext::{percentile, strip};

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub text: String,
    /// Relative to the table.
    pub bbox: [f64; 4],
}

fn dynamic_gap_threshold(page: &Page, img: [f64; 2], default: f64) -> f64 {
    let mut gaps = Vec::new();
    for span in page.blocks.iter().flat_map(|b| &b.lines).flat_map(|l| &l.spans) {
        for pair in span.chars.windows(2) {
            let (a, b) = (pair[0].bbox.0, pair[1].bbox.0);
            gaps.push(match page.rotation {
                90 => (b[1] - a[3]) / img[1],
                180 => (a[0] - b[2]) / img[0],
                270 => (a[1] - b[3]) / img[1],
                _ => (b[0] - a[2]) / img[0],
            });
        }
    }
    if gaps.len() > 100 { percentile(&gaps, 80.0) } else { default }
}

fn is_same_span(b: &[f64; 4], c: &[f64; 4], img: [f64; 2], threshold: f64, rotation: i32) -> bool {
    match rotation {
        90 => {
            (b[0] - c[0]) / img[0] < threshold
                && (b[1] - c[3]).abs() / img[1] < threshold
                && (b[0] - c[0]).abs() / img[0] < threshold * 5.0
        }
        180 => {
            (c[0] - b[2]) / img[0] < threshold
                && (b[1] - c[1]).abs() / img[1] < threshold
                && (c[0] - b[2]).abs() / img[0] < threshold * 5.0
        }
        270 => {
            (b[0] - c[0]) / img[0] < threshold
                && (b[3] - c[1]).abs() / img[1] < threshold
                && (b[0] - c[0]).abs() / img[0] < threshold * 5.0
        }
        _ => {
            (b[0] - c[2]) / img[0] < threshold
                && (b[1] - c[1]).abs() / img[1] < threshold
                // sic: the reference divides this horizontal gap by the height
                && (b[0] - c[2]).abs() / img[1] < threshold * 5.0
        }
    }
}

/// Text fragments inside each table. Tables are in image coordinates; `page`
/// must have been extracted with `keep_chars`.
pub fn table_cell_text(tables: &[[f64; 4]], page: &Page, img_size: [f64; 2]) -> Vec<Vec<TableCell>> {
    let space_threshold = py_max(0.01, dynamic_gap_threshold(page, img_size, 0.01));
    tables
        .iter()
        .map(|table| {
            let mut cells: Vec<TableCell> = Vec::new();
            let mut flush = |current: Option<TableCell>| {
                if let Some(cell) = current
                    && !strip(&cell.text).is_empty()
                {
                    cells.push(cell);
                }
            };
            for line in page.blocks.iter().flat_map(|b| &b.lines) {
                if line.bbox.rescale(img_size, page).intersection_pct(&Bbox(*table)) < 0.8 {
                    continue;
                }
                let mut current: Option<TableCell> = None;
                for char in line.spans.iter().flat_map(|s| &s.chars) {
                    if matches!(char.char, '\r' | '\n') {
                        flush(current.take());
                        continue;
                    }
                    let bbox = char.bbox.rescale(img_size, page).0;
                    match &mut current {
                        Some(cell) if is_same_span(&bbox, &cell.bbox, img_size, space_threshold, page.rotation) => {
                            cell.text.push(char.char);
                            let c = cell.bbox;
                            cell.bbox = [
                                py_min(c[0], bbox[0]),
                                py_min(c[1], bbox[1]),
                                py_max(c[2], bbox[2]),
                                py_max(c[3], bbox[3]),
                            ];
                        }
                        _ => {
                            flush(current.take());
                            current = Some(TableCell { text: char.char.to_string(), bbox });
                        }
                    }
                }
                flush(current);
            }
            for cell in &mut cells {
                let b = cell.bbox;
                cell.bbox = [b[0] - table[0], b[1] - table[1], b[2] - table[0], b[3] - table[1]];
            }
            sort_by_position(cells, |c| c.bbox)
        })
        .collect()
}
