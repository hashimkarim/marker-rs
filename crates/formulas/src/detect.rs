//! PP-DocLayoutV4, of whose 25 kinds of regions only the formulas are used.

use std::path::Path;

use imgops::Gray;
use indra::{Folder, Formula, Input, Result, Session, Tensor};

/// The model takes pages as squares of this many pixels.
const SIDE: usize = 800;
const DISPLAY: f32 = 5.0;
const INLINE: f32 = 15.0;
/// The threshold in the model's own configuration.
const MIN_SCORE: f32 = 0.5;

pub struct Detector {
    session: Session,
}

/// The share of the smaller box that two boxes have in common.
fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let area = |b: &[f32; 4]| (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let shared = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    area(&shared) / area(a).min(area(b)).max(1.0)
}

/// Per output position the four pixels it is made of and their weights.
fn cubic_table(source: usize) -> Vec<[(usize, f64); 4]> {
    const A: f64 = -0.75;
    let weight = |x: f64| match x.abs() {
        x if x <= 1.0 => ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0,
        x if x < 2.0 => ((A * x - 5.0 * A) * x + 8.0 * A) * x - 4.0 * A,
        _ => 0.0,
    };
    let one = |to: usize| {
        let x = (to as f64 + 0.5) * source as f64 / SIDE as f64 - 0.5;
        let place = |i: usize| x.floor() + i as f64 - 1.0;
        [0, 1, 2, 3].map(|i| (place(i).clamp(0.0, source as f64 - 1.0) as usize, weight(x - place(i))))
    };
    (0..SIDE).map(one).collect()
}

/// `cv2.resize(page, (800, 800), interpolation=cv2.INTER_CUBIC)`: OpenCV has
/// another value, by 1, for about one pixel in 100,000.
fn resize(page: &Gray) -> Vec<u8> {
    let columns = cubic_table(page.w);
    let wide: Vec<f64> = (0..page.h)
        .flat_map(|y| {
            let row = page.row(y);
            columns.iter().map(|c| c.iter().map(|&(x, part)| f64::from(row[x]) * part).sum())
        })
        .collect();
    let mut out = Vec::with_capacity(SIDE * SIDE);
    for rows in cubic_table(page.h) {
        let rows = rows.map(|(y, part)| (&wide[y * SIDE..][..SIDE], part));
        out.extend(
            (0..SIDE).map(|x| rows.iter().map(|(row, part)| row[x] * part).sum::<f64>().round_ties_even() as u8),
        );
    }
    out
}

impl Detector {
    pub fn load(dir: &Path, threads: usize) -> Result<Detector> {
        const NAME: &str = "inference.onnx";
        Ok(Detector { session: Folder::load(dir, threads, |name| name == NAME)?.session(NAME)? })
    }

    /// The boxes of a page's formulas, without two for the same place.
    pub fn find(&self, page: &Gray) -> Result<Vec<Formula>> {
        let small = resize(page);
        let values = small.iter().map(|&v| f32::from(v) / 255.0);
        let image = Tensor::new(&[1, 3, SIDE, SIDE], values.clone().chain(values.clone()).chain(values).collect());
        let shape = Tensor::new(&[1, 2], vec![SIDE as f32; 2]);
        let scale = Tensor::new(&[1, 2], vec![SIDE as f32 / page.h as f32, SIDE as f32 / page.w as f32]);
        let feed =
            [("im_shape", Input::F32(&shape)), ("image", Input::F32(&image)), ("scale_factor", Input::F32(&scale))];
        // Rows of a kind, a score and the four corners.
        let rows = self.session.run_for(&feed, &["fetch_name_0"])?.f32(0);
        let mut found: Vec<&[f32; 10]> = rows.data.as_chunks().0.iter().filter(|r| r[1] >= MIN_SCORE).collect();
        found.sort_by(|a, b| b[1].total_cmp(&a[1]));
        let mut out: Vec<Formula> = Vec::new();
        for row in found.into_iter().filter(|r| r[0] == DISPLAY || r[0] == INLINE) {
            let edge = |from: usize, pick: fn(f32, f32) -> f32| row[from..].iter().copied().step_by(2).reduce(pick);
            let (x0, y0) = (edge(2, f32::min).unwrap_or(0.0).max(0.0), edge(3, f32::min).unwrap_or(0.0).max(0.0));
            let (x1, y1) = (edge(2, f32::max).unwrap_or(0.0), edge(3, f32::max).unwrap_or(0.0));
            let bbox = [x0, y0, x1.min(page.w as f32), y1.min(page.h as f32)];
            if bbox[2] - bbox[0] >= 2.0 && bbox[3] - bbox[1] >= 2.0 && out.iter().all(|f| overlap(&f.bbox, &bbox) < 0.5)
            {
                out.push(Formula { bbox, display: row[0] == DISPLAY, latex: None });
            }
        }
        Ok(out)
    }
}
