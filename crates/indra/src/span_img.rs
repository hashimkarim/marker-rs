//! Finds inline math in lines that MathRec does not read whole, from the image.

use std::path::Path;

use crate::Box5;
use crate::Result;
use crate::lines::{Ink, PAD_X, line_batches, pad_batch};
use crate::math::read_json;
use crate::session::{Input, Session};

pub struct SpanTagger {
    session: Session,
    pub height: usize,
    stride: usize,
    threshold: f32,
    min_cols: usize,
    merge_cols: usize,
    /// a reading without structure replaces the characters too
    pub accept_plain: bool,
}

impl SpanTagger {
    pub fn load(dir: &Path, threads: usize) -> Result<Option<SpanTagger>> {
        let (model, meta) = (dir.join("math_span_img.onnx"), dir.join("math_span_img.json"));
        if !model.exists() || !meta.exists() {
            return Ok(None);
        }
        let meta = read_json(&meta)?;
        let size = |key: &str, default: u64| meta[key].as_u64().unwrap_or(default) as usize;
        Ok(Some(SpanTagger {
            session: Session::load(&model, threads)?,
            height: size("height", 32),
            stride: size("stride", 4),
            threshold: meta["threshold"].as_f64().unwrap_or(0.5) as f32,
            min_cols: size("min_cols", 2),
            merge_cols: size("merge_cols", 1),
            accept_plain: meta["accept_plain"].as_bool().unwrap_or(false),
        }))
    }

    /// Column runs at or above the threshold, short gaps joined.
    fn runs(&self, prob: &[f32]) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut open = None;
        for (i, &p) in prob.iter().chain([&0.0]).enumerate() {
            match open {
                None if p >= self.threshold => open = Some(i),
                Some(a) if p < self.threshold => {
                    match out.last_mut() {
                        Some(last) if a - last.1 <= self.merge_cols => last.1 = i,
                        _ => out.push((a, i)),
                    }
                    open = None;
                }
                _ => {}
            }
        }
        out.retain(|r| r.1 - r.0 >= self.min_cols);
        out
    }

    /// Per ink map: the pixel columns that hold math.
    pub fn spans(&self, crops: &[Ink]) -> Result<Vec<Vec<(usize, usize)>>> {
        let mut out = vec![Vec::new(); crops.len()];
        let widths: Vec<usize> = crops.iter().map(|c| c.w).collect();
        for batch in line_batches(&widths) {
            let (x, w) = pad_batch(&batch.iter().map(|&j| &crops[j]).collect::<Vec<_>>());
            let prob = self.session.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?.f32(0);
            for (k, &j) in batch.iter().enumerate() {
                let row = prob.at(k);
                let n = (crops[j].w / self.stride).min(row.len());
                out[j] = self.runs(&row[..n]).iter().map(|r| (r.0 * self.stride, r.1 * self.stride)).collect();
            }
        }
        Ok(out)
    }
}

/// The page x where a line's crop starts, and page pixels per crop pixel.
pub fn crop_origin(b: &Box5, crop_width: f64) -> (f64, f64) {
    let [x0, y0, x1, y1] = [b[0], b[1], b[2], b[3]].map(f64::from);
    let h = (y1 - y0).max(1.0);
    let left = (x0 - PAD_X * h).floor();
    (left, ((x1 + PAD_X * h).ceil() - left) / crop_width)
}
