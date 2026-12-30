//! The models of one folder, and what each of them does with a page: line
//! detection, recognition, agreement with a text layer, reading order.

use std::collections::HashMap;
use std::path::Path;

use imgops::{Gray, Image, dilate, resize_linear};
use pyext::{exp_f32, is_alpha, log_f32, mean_f32, median_f32, pairwise_sum_f32};

use crate::agree::{Alignment, forced_gaps, layer_text, target_ids, writes};
use crate::detect::{self, OUT_STRIDE, page_to_input};
use crate::formula::Formula;
use crate::lines::{Ink, crop_line, crop_lines, crop_width, is_dark_line, line_batches, pad_batch, parallel, widen};
use crate::lm::LanguageModel;
use crate::math::{MATH_MIN_CONF, MathReader, read_json};
use crate::math_text::{Reading, has_math, latin_line};
use crate::order;
use crate::session::{Folder, Input, Session, Tensor};
use crate::span_img::{SpanTagger, crop_origin};
use crate::table_rel::TableModels;
use crate::table_verify::TableVerifier;
use crate::token::{Kind, Token, splice};
use crate::vocab::Vocab;
use crate::{Box5, Result};

const ADAPTIVE_MIN_H: f64 = 9.0;
const ADAPTIVE_TARGET_H: f64 = 12.0;
const ADAPTIVE_MAX_SIDE: f64 = 2048.0;
const TILE_MIN_SIDE: usize = 4096;
const TILE_SCALE: f64 = 0.75;
const TILE: usize = 1024;
const TILE_OVERLAP: usize = 128;
const TILE_REGION_P: f64 = 0.15;
/// A line under this confidence gets no text.
pub const MIN_CONF: f64 = 0.5;
const ROUTE_SURE: f64 = 0.95;

/// One line as read: its text, confidence and tokens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Read {
    pub text: String,
    pub conf: f64,
    pub tokens: Vec<Token>,
}

/// What a page's reading leaves for its assembly, and one page for the next.
#[derive(Default)]
pub struct State {
    /// whether the last assembled page reads right to left
    pub page_rtl: Option<bool>,
    /// lines that MathRec's reading replaced, by that reading
    pub accepted: HashMap<String, (Read, Reading)>,
    /// display formulas that another model has read
    pub display: Vec<Formula>,
}

pub struct Recognizer {
    session: Session,
    pub vocab: Vocab,
    /// lines are widened by this much
    xscale: f64,
    lm: Option<LanguageModel>,
}

struct Handwriting {
    session: Session,
    classifier: Option<Session>,
    height: usize,
    window: usize,
    route_min: f32,
}

pub struct Ocr {
    pub threads: usize,
    /// tables from the order model's row, column and cell heads
    pub table_heads: bool,
    det: Session,
    rec: Recognizer,
    /// other scripts, by name
    groups: Vec<(String, Recognizer)>,
    script: Option<(Session, Vec<String>)>,
    handwriting: Option<Handwriting>,
    order: Option<Session>,
    thumbs: Option<(usize, usize)>,
    pub orient: Option<Session>,
    pub math: Option<MathReader>,
    span_tagger: Option<SpanTagger>,
    pub tables: Option<TableModels>,
    /// for pages read by OCR, and for text layers
    pub verifiers: [Option<TableVerifier>; 2],
    pub rotated_lines: bool,
    pub column_classifier: Option<Session>,
    pub long_side: usize,
    height: usize,
    window: usize,
}

/// The detector's view of a page.
pub struct Detection {
    pub boxes: Vec<Box5>,
    pub input: Ink,
    pub scale: f64,
    text_logit: Image<f32>,
}

/// Which recognizer reads a line.
#[derive(Clone, Copy, PartialEq)]
enum Reader {
    Base,
    Group(usize),
    Handwriting,
}

/// The order model's layout heads for the N lines of a page.
#[derive(Clone)]
pub struct Layout {
    /// [N, 10] logits of the block classes
    pub class: Tensor<f32>,
    /// [N, N] logits "same block"
    pub same: Tensor<f32>,
    /// [3, N, N] logits "same row, column, cell"
    pub table: Option<Tensor<f32>>,
}

impl Layout {
    /// Adds a line that is a block of its own, of the class of another line.
    pub fn add_line(&mut self, like: Option<usize>) {
        let n = self.same.shape[0];
        let classes = self.class.shape[1];
        let class = like.map_or(vec![0.0; classes], |i| self.class.at(i).to_vec());
        self.class.data.extend(class);
        self.class.shape[0] = n + 1;
        let widen = |square: &[f32]| -> Vec<f32> {
            let rows = square.chunks_exact(n).flat_map(|row| row.iter().copied().chain([-1.0]));
            rows.chain(vec![-1.0; n + 1]).collect()
        };
        self.same = Tensor::new(&[n + 1, n + 1], widen(&self.same.data));
        if let Some(table) = &mut self.table {
            *table = Tensor::new(&[3, n + 1, n + 1], table.data.chunks_exact(n * n).flat_map(widen).collect());
        }
    }
}

fn heights(boxes: &[Box5]) -> Vec<f32> {
    boxes.iter().map(|b| b[3] - b[1]).collect()
}

/// Boxes in the detector's pixels as page pixels, inside the page.
pub fn to_page(boxes: &mut [Box5], scale: f64, gray: &Gray) {
    let limit = [gray.w as f32, gray.h as f32, gray.w as f32, gray.h as f32];
    for b in boxes {
        for (v, limit) in b.iter_mut().zip(limit) {
            *v = (*v / scale as f32).clamp(0.0, limit);
        }
    }
}

/// The probability of the best class of a frame.
fn peak_prob(logits: &[f32]) -> f32 {
    let m = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = logits.iter().map(|&v| exp_f32(v - m)).collect();
    1.0 / pairwise_sum_f32(&e)
}

/// The blank's log-probability and the 8 most likely classes of a frame.
fn top_k(logits: &[f32]) -> (f32, Vec<(f32, usize)>) {
    const K: usize = 8;
    let m = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = logits.iter().map(|&v| exp_f32(v - m)).collect();
    let total = m + log_f32(pairwise_sum_f32(&e));
    let mut top: Vec<(f32, usize)> = Vec::with_capacity(K + 1);
    for (i, &v) in logits.iter().enumerate() {
        if top.len() < K || v > top[K - 1].0 {
            let at = top.partition_point(|t| t.0 >= v);
            top.insert(at, (v, i));
            top.truncate(K);
        }
    }
    top.iter_mut().for_each(|t| t.0 -= total);
    (logits[0] - total, top)
}

/// Frames where a new character starts.
fn character_frames(ids: &[i64]) -> Vec<usize> {
    (0..ids.len()).filter(|&t| ids[t] != 0 && (t == 0 || ids[t] != ids[t - 1])).collect()
}

fn argmax(row: &[f32]) -> usize {
    let mut at = 0;
    for (i, &v) in row.iter().enumerate() {
        if v > row[at] {
            at = i;
        }
    }
    at
}

impl Ocr {
    /// Loads every model of the folder that is there; the detector, the main
    /// recognizer and `meta.json` must be.
    pub fn load(dir: &Path, threads: usize, math: bool, table_heads: bool) -> Result<Ocr> {
        let meta = read_json(&dir.join("meta.json"))?;
        let number = |key: &str| meta[key].as_f64();
        let need = |key: &str| number(key).ok_or_else(|| format!("meta.json: no {key}"));
        let text = |key: &str| meta[key].as_str().ok_or_else(|| format!("meta.json: no {key}"));
        let int8 = dir.join("rec.int8.onnx").exists();
        let models = Folder::load(dir, threads, |name| match name {
            "rec.onnx" => !int8,
            "math_span.onnx" => false, // the tagger of images replaces it
            _ => math || !name.starts_with("math"),
        })?;
        let session = |name: &str| models.session(name);
        let optional = |name: &str| models.optional(name);
        let enabled = |name: &str| std::env::var(name).as_deref() != Ok("0");

        let language = |file: &str, group: &str| {
            let path = dir.join(file);
            path.exists().then(|| LanguageModel::new(path, &meta["lm_params"][group]))
        };
        let rec = Recognizer {
            session: session(if int8 { "rec.int8.onnx" } else { "rec.onnx" })?,
            vocab: Vocab::from_json(text("vocab")?)?,
            xscale: 1.0,
            lm: language("lm.npz", "base"),
        };
        let mut groups = Vec::new();
        for (key, vocab) in meta.as_object().into_iter().flatten() {
            let Some(name) = key.strip_prefix("vocab_") else { continue };
            if let Some(session) = optional(&format!("rec_{name}.onnx"))? {
                let vocab = Vocab::from_json(vocab.as_str().unwrap_or_default())?;
                let xscale = number(&format!("rec_xscale_{name}")).unwrap_or(1.0);
                let lm = language(&format!("lm_{name}.npz"), name);
                groups.push((name.to_owned(), Recognizer { session, vocab, xscale, lm }));
            }
        }
        let script = match optional("script.onnx")?.filter(|_| !groups.is_empty()) {
            None => None,
            Some(session) => {
                let names = meta["script_groups"].as_array().ok_or("meta.json: no script_groups")?;
                Some((session, names.iter().filter_map(|n| n.as_str()).map(str::to_owned).collect()))
            }
        };
        let height = need("rec_height")? as usize;
        let window = number("rec_window").unwrap_or(1.0) as usize;
        let handwriting = match optional("rec_hw.onnx")? {
            None => None,
            Some(session) => Some(Handwriting {
                session,
                classifier: optional("hw.onnx")?,
                height: number("rec_hw_height").map_or(height, |v| v as usize),
                window: number("rec_hw_window").map_or(window, |v| v as usize),
                route_min: number("hw_route_min").unwrap_or(0.5) as f32,
            }),
        };
        let order = optional("order.onnx")?;
        let thumbs = order.as_ref().and_then(|o| {
            let shape = &o.inputs.iter().find(|i| i.0 == "thumbs")?.1;
            let [.., h, w] = shape[..] else { return None };
            Some((h as usize, w as usize))
        });
        if thumbs.is_some() && meta["order_thumbs_interp"] != "linear" {
            return Err("meta.json: only linear thumbnails are supported".into());
        }
        let verify = dir.join("table_verify.json");
        let verifiers = if verify.exists() && enabled("INDRA_TABLE_VERIFY") {
            let v = read_json(&verify)?;
            let layer = v.get("layer").map(TableVerifier::from_json).transpose()?;
            [Some(TableVerifier::from_json(&v)?), layer]
        } else {
            [None, None]
        };
        Ok(Ocr {
            threads,
            table_heads,
            det: session("det.onnx")?,
            rec,
            groups,
            script,
            handwriting,
            order,
            thumbs,
            orient: optional("orient.onnx")?,
            math: math.then(|| MathReader::load(&models)).transpose()?,
            span_tagger: if math { SpanTagger::load(&models)? } else { None },
            tables: if enabled("INDRA_TSR") { TableModels::load(&models, &meta)? } else { None },
            verifiers,
            rotated_lines: std::env::var("INDRA_ROT_GATE").as_deref() == Ok("1"),
            column_classifier: optional("rotcls.onnx")?,
            long_side: need("det_long_side")? as usize,
            height,
            window,
        })
    }

    pub fn vocab(&self) -> &Vocab {
        &self.rec.vocab
    }

    /// The vocabulary of every recognizer.
    pub fn vocabs(&self) -> Vec<&Vocab> {
        std::iter::once(&self.rec.vocab).chain(self.groups.iter().map(|g| &g.1.vocab)).collect()
    }

    pub fn line_height(&self) -> usize {
        self.height
    }

    /// Line boxes in the detector's pixels at a given long side.
    pub fn detect_at(&self, gray: &Gray, long_side: usize) -> Result<Detection> {
        let (input, scale) = page_to_input(gray, long_side);
        let x = Tensor::new(&[1, 1, input.h, input.w], input.data.clone());
        let out = self.det.run(&[("x", Input::F32(&x))])?.f32(0);
        let (h, w) = (out.shape[2], out.shape[3]);
        let [core, top, bottom] = [0, 1, 2].map(|c| &out.data[c * w * h..(c + 1) * w * h]);
        let text_logit = Image::from_vec(w, h, core.to_vec());
        Ok(Detection { boxes: detect::decode(&text_logit, top, bottom), input, scale, text_logit })
    }

    /// Line boxes in page pixels, with a second pass at a higher scale for
    /// small text and a third in tiles for very large pages.
    pub fn detect(&self, gray: &Gray) -> Result<Detection> {
        let mut found = self.detect_at(gray, self.long_side)?;
        let height = |d: &Detection| median_f32(&heights(&d.boxes)) as f64;
        if found.boxes.len() >= 8 {
            let h = height(&found);
            if h < ADAPTIVE_MIN_H {
                let side = (self.long_side as f64 * ADAPTIVE_TARGET_H / h.max(1.0)).min(ADAPTIVE_MAX_SIDE);
                let side = side as usize / 32 * 32;
                if side > self.long_side {
                    found = self.detect_at(gray, side)?;
                }
            }
        }
        if gray.w.max(gray.h) > TILE_MIN_SIDE && found.boxes.len() >= 8 && height(&found) < ADAPTIVE_MIN_H {
            found.boxes = self.detect_tiled(gray, &found)?;
        } else {
            to_page(&mut found.boxes, found.scale, gray);
        }
        Ok(found)
    }

    /// Line boxes from overlapping tiles over the page's text regions. Each
    /// tile keeps the boxes centred in its core; pieces of one line from two
    /// tiles are joined.
    fn detect_tiled(&self, gray: &Gray, whole: &Detection) -> Result<Vec<Box5>> {
        struct Piece {
            tile: (usize, usize),
            b: Box5,
            at_edge: bool,
        }
        let level = (TILE_REGION_P / (1.0 - TILE_REGION_P)).ln();
        let logit = &whole.text_logit;
        let text = logit.data.iter().map(|&v| u8::from(v as f64 > level)).collect();
        let region = dilate(&Gray::from_vec(logit.w, logit.h, text), 5, 5);
        let (k, step) = (TILE_SCALE, TILE - TILE_OVERLAP);
        let span = TILE as f64 / k;
        let (w, h) = (gray.w as f64, gray.h as f64);
        let (sw, sh) = ((w * k).ceil() as usize, (h * k).ceil() as usize);
        let starts = |side: usize| (0..side.saturating_sub(TILE_OVERLAP).max(1)).step_by(step);
        let margin = TILE_OVERLAP as f64 / 2.0 / k;
        let mut found: Vec<Piece> = Vec::new();
        for ty in starts(sh) {
            for tx in starts(sw) {
                let (py0, px0) = (ty as f64 / k, tx as f64 / k);
                let (py1, px1) = (h.min(py0 + span), w.min(px0 + span));
                let from = |v: f64| (v * whole.scale / OUT_STRIDE as f64) as usize;
                let to = |v: f64, n: usize| ((v * whole.scale / OUT_STRIDE as f64).ceil() as usize + 1).min(n);
                let (rx, ry) = (from(px0)..to(px1, region.w), from(py0)..to(py1, region.h));
                if !ry.into_iter().any(|y| region.row(y).get(rx.clone()).is_some_and(|r| r.contains(&1))) {
                    continue;
                }
                let crop = gray.crop(px0 as usize, py0 as usize, px1.ceil() as usize, py1.ceil() as usize);
                let side = (crop.w.max(crop.h) as f64 * k).round_ties_even() as usize;
                let tile = self.detect_at(&crop, side)?;
                let core = [
                    px0 + if tx > 0 { margin } else { -1e9 },
                    py0 + if ty > 0 { margin } else { -1e9 },
                    px1 - if tx + step < sw - TILE_OVERLAP { margin } else { -1e9 },
                    py1 - if ty + step < sh - TILE_OVERLAP { margin } else { -1e9 },
                ]
                .map(|v| v as f32);
                for mut b in tile.boxes {
                    for (v, origin) in b.iter_mut().zip([px0, py0, px0, py0]) {
                        *v = *v / tile.scale as f32 + origin as f32;
                    }
                    let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                    if cx < core[0] || cx >= core[2] || cy < core[1] || cy >= core[3] {
                        continue;
                    }
                    let lh = b[3] - b[1];
                    let at_edge =
                        b[0] < core[0] + lh || b[2] > core[2] - lh || b[1] < core[1] + lh || b[3] > core[3] - lh;
                    found.push(Piece { tile: (ty, tx), b, at_edge });
                }
            }
        }
        let mut alive = vec![true; found.len()];
        let edge: Vec<usize> = (0..found.len()).filter(|&i| found[i].at_edge).collect();
        for &a in &edge {
            if !alive[a] {
                continue;
            }
            for &c in &edge {
                if c == a || !alive[c] || found[c].tile == found[a].tile {
                    continue;
                }
                let (p, q) = (found[a].b, found[c].b);
                let height = (p[3] - p[1]).min(q[3] - q[1]);
                let overlap = p[3].min(q[3]) - p[1].max(q[1]);
                let gap = p[0].max(q[0]) - p[2].min(q[2]);
                if height > 0.0 && overlap > 0.5 * height && gap < height {
                    found[a].b = [p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3]), p[4].max(q[4])];
                    alive[c] = false;
                }
            }
        }
        let mut out: Vec<Box5> = found.iter().zip(alive).filter(|f| f.1).map(|f| f.0.b).collect();
        to_page(&mut out, 1.0, gray);
        Ok(out)
    }

    fn darkness(&self, gray: &Gray, boxes: &[Box5]) -> Option<Vec<bool>> {
        (self.window > 1).then(|| parallel(boxes.len(), self.threads, |i| is_dark_line(gray, &boxes[i])))
    }

    /// The line bands, and the taller windows that the main recognizer reads.
    fn crops(&self, gray: &Gray, boxes: &[Box5], dark: Option<&[bool]>) -> (Vec<Ink>, Option<Vec<Ink>>) {
        let band = crop_lines(gray, boxes, self.height, 1, dark, self.threads);
        let tall = (self.window > 1).then(|| crop_lines(gray, boxes, self.height, self.window, dark, self.threads));
        (band, tall)
    }

    /// Per line, the recognizer of its script and whether the classifier is
    /// sure of it.
    fn line_groups(&self, crops: &[Ink]) -> Result<Vec<(Reader, bool)>> {
        let Some((session, names)) = &self.script else {
            return Ok(vec![(Reader::Base, true); crops.len()]);
        };
        let mut out = vec![(Reader::Base, true); crops.len()];
        let widths: Vec<usize> = crops.iter().map(|c| c.w).collect();
        for batch in line_batches(&widths) {
            let (x, w) = pad_batch(&batch.iter().map(|&j| &crops[j]).collect::<Vec<_>>());
            let p = session.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?.f32(0);
            for (k, &j) in batch.iter().enumerate() {
                let row = p.at(k);
                let best = argmax(row);
                let group = self.groups.iter().position(|g| Some(&g.0) == names.get(best));
                out[j] = (group.map_or(Reader::Base, Reader::Group), row[best] as f64 > ROUTE_SURE);
            }
        }
        Ok(out)
    }

    /// Per line, whether the handwriting recognizer reads it.
    fn handwritten(&self, hw: &Handwriting, crops: &[Ink]) -> Result<Vec<bool>> {
        match std::env::var("INDRA_HW_ROUTE").as_deref() {
            Ok("all") => return Ok(vec![true; crops.len()]),
            Ok("none") => return Ok(vec![false; crops.len()]),
            _ => {}
        }
        let mut out = vec![false; crops.len()];
        let Some(session) = &hw.classifier else { return Ok(out) };
        let widths: Vec<usize> = crops.iter().map(|c| c.w).collect();
        for batch in line_batches(&widths) {
            let (x, w) = pad_batch(&batch.iter().map(|&j| &crops[j]).collect::<Vec<_>>());
            let p = session.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?.f32(0);
            for (k, &j) in batch.iter().enumerate() {
                out[j] = p.at(k)[0] >= hw.route_min;
            }
        }
        Ok(out)
    }

    /// Every line's text, confidence and tokens. `vertical`: the page is set in
    /// vertical columns and was turned a quarter turn.
    pub fn recognize(&self, state: &mut State, gray: &Gray, boxes: &[Box5], vertical: bool) -> Result<Vec<Read>> {
        let n = boxes.len();
        let mut out = vec![Read::default(); n];
        if n == 0 {
            return Ok(out);
        }
        let dark = self.darkness(gray, boxes);
        let (crops, tall) = self.crops(gray, boxes, dark.as_deref());
        let cjk = self.groups.iter().position(|g| g.0 == "cjk");
        let mut jobs: Vec<(Reader, Vec<usize>)> = Vec::new();
        if let Some(cjk) = cjk.filter(|_| vertical) {
            jobs.push((Reader::Group(cjk), (0..n).collect()));
        } else {
            let routes = self.line_groups(&crops)?;
            let lines = |f: &dyn Fn(&(Reader, bool)) -> bool| (0..n).filter(|&j| f(&routes[j])).collect::<Vec<_>>();
            // the main recognizer also reads the lines of an unsure script
            jobs.push((Reader::Base, lines(&|r| r.0 == Reader::Base || !r.1)));
            for g in 0..self.groups.len() {
                jobs.push((Reader::Group(g), lines(&|r| r.0 == Reader::Group(g))));
            }
        }
        if let Some(hw) = self.handwriting.as_ref().filter(|_| !vertical) {
            let written = self.handwritten(hw, &crops)?;
            let (moved, kept) = jobs[0].1.iter().partition(|&&j| written[j]);
            jobs[0].1 = kept;
            jobs.push((Reader::Handwriting, moved));
        }
        let mut confs = vec![-1.0; n];
        for (reader, lines) in &jobs {
            self.read_lines(
                *reader,
                lines,
                gray,
                boxes,
                &crops,
                tall.as_deref(),
                dark.as_deref(),
                &mut confs,
                &mut out,
            )?;
        }
        if let Some(math) = &self.math {
            self.read_math(state, math, gray, boxes, &crops, vertical, &mut out)?;
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn read_lines(
        &self,
        reader: Reader,
        lines: &[usize],
        gray: &Gray,
        boxes: &[Box5],
        crops: &[Ink],
        tall: Option<&[Ink]>,
        dark: Option<&[bool]>,
        confs: &mut [f64],
        out: &mut [Read],
    ) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let Recognizer { session, vocab, xscale, lm } = match reader {
            Reader::Group(g) => &self.groups[g].1,
            _ => &self.rec,
        };
        let (session, xscale) = match (reader, &self.handwriting) {
            (Reader::Handwriting, Some(hw)) => (&hw.session, 1.0),
            _ => (session, *xscale),
        };
        let own: Vec<Ink>;
        let (widths, inks): (Vec<usize>, Vec<&Ink>) = match (reader, &self.handwriting) {
            (Reader::Handwriting, Some(hw)) => {
                own = parallel(lines.len(), self.threads, |i| {
                    let j = lines[i];
                    crop_line(gray, &boxes[j], hw.height, hw.window, dark.map(|d| d[j]))
                });
                (lines.iter().map(|&j| crop_width(&boxes[j], hw.height)).collect(), own.iter().collect())
            }
            (Reader::Base, _) => {
                let source = tall.unwrap_or(crops);
                (lines.iter().map(|&j| crops[j].w).collect(), lines.iter().map(|&j| &source[j]).collect())
            }
            _ => (lines.iter().map(|&j| crops[j].w).collect(), lines.iter().map(|&j| &crops[j]).collect()),
        };
        for batch in line_batches(&widths) {
            let wide: Vec<Ink> =
                if xscale == 1.0 { Vec::new() } else { batch.iter().map(|&i| widen(inks[i], xscale)).collect() };
            let part: Vec<&Ink> =
                if xscale == 1.0 { batch.iter().map(|&i| inks[i]).collect() } else { wide.iter().collect() };
            let (x, w) = pad_batch(&part);
            let mut result = session.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?;
            let (ids, lengths, logits) = (result.i64(0), result.i64(1), result.f32(2));
            let stride = x.shape[3] as f64 / ids.shape[1].max(1) as f64;
            let classes = logits.shape[2];
            for (k, &i) in batch.iter().enumerate() {
                let j = lines[i];
                let ids = &ids.at(k)[..lengths.data[k] as usize];
                let frames = character_frames(ids);
                let peaks: Vec<f32> =
                    frames.iter().map(|&t| peak_prob(&logits.at(k)[t * classes..(t + 1) * classes])).collect();
                let conf = if peaks.is_empty() { 0.0 } else { mean_f32(&peaks) as f64 };
                if conf <= confs[j] {
                    continue;
                }
                confs[j] = conf;
                if conf < MIN_CONF {
                    out[j] = Read { conf, ..Read::default() };
                    continue;
                }
                let found: Vec<(usize, usize)> = match lm {
                    Some(lm) if conf < lm.gate => {
                        lm.search(&logits.at(k)[..lengths.data[k] as usize * classes], classes)?
                    }
                    _ => frames.iter().map(|&t| (ids[t] as usize, t)).collect(),
                };
                let (left, per_pixel) = crop_origin(&boxes[j], widths[i] as f64 * xscale);
                let tokens = found
                    .iter()
                    .map(|&(id, t)| {
                        let x = left + (t as f64 + 0.5) * stride * per_pixel;
                        match reader {
                            Reader::Group(_) => Token::text(vocab.token(id).to_owned(), x, None),
                            _ => Token { kind: Kind::Id(id), x, seq: None },
                        }
                    })
                    .collect();
                out[j] = Read { text: vocab.decode(found.iter().map(|f| f.0)), conf, tokens };
            }
        }
        Ok(())
    }

    /// Reads lines that hold math as LaTeX where that reading is trusted.
    #[allow(clippy::too_many_arguments)]
    fn read_math(
        &self,
        state: &mut State,
        math: &MathReader,
        gray: &Gray,
        boxes: &[Box5],
        crops: &[Ink],
        vertical: bool,
        out: &mut [Read],
    ) -> Result<()> {
        let (candidates, others): (Vec<usize>, Vec<usize>) =
            (0..out.len()).partition(|&j| latin_line(&out[j].text) || math.writes(&out[j].text));
        let picked = {
            let inks: Vec<&Ink> = candidates.iter().map(|&j| &crops[j]).collect();
            let drafts: Vec<&str> = candidates.iter().map(|&j| out[j].text.as_str()).collect();
            math.select(&inks, &drafts, "ocr")?
        };
        let lines: Vec<usize> = picked.into_iter().map(|c| candidates[c]).collect();
        let targets: Vec<Box5> = lines.iter().map(|&j| boxes[j]).collect();
        for (&j, (text, conf)) in lines.iter().zip(math.read(gray, &targets, self.threads)?) {
            let reading = Reading { text, conf, draft: out[j].text.clone(), draft_conf: out[j].conf };
            if let Some(merged) = math.accept(&reading, false) {
                let center = (boxes[j][0] + boxes[j][2]) as f64 / 2.0;
                let line =
                    Read { text: merged.clone(), conf: 1.0, tokens: vec![Token::text(merged.clone(), center, None)] };
                let plain = std::mem::replace(&mut out[j], line);
                state.accepted.insert(merged, (plain, reading));
            }
        }
        match &self.span_tagger {
            Some(tagger) if !vertical => self.read_spans(tagger, math, gray, boxes, &others, out),
            _ => Ok(()),
        }
    }

    /// Inline math in lines that MathRec does not read whole.
    fn read_spans(
        &self,
        tagger: &SpanTagger,
        math: &MathReader,
        gray: &Gray,
        boxes: &[Box5],
        lines: &[usize],
        out: &mut [Read],
    ) -> Result<()> {
        let lines: Vec<usize> =
            lines.iter().copied().filter(|&j| !out[j].tokens.is_empty() && out[j].text.chars().any(is_alpha)).collect();
        let targets: Vec<Box5> = lines.iter().map(|&j| boxes[j]).collect();
        let crops = crop_lines(gray, &targets, tagger.height, 1, None, self.threads);
        let mut spans: Vec<(usize, f64, f64)> = Vec::new();
        for ((&j, crop), found) in lines.iter().zip(&crops).zip(tagger.spans(&crops)?) {
            let (left, per_pixel) = crop_origin(&boxes[j], crop.w as f64);
            spans.extend(found.iter().map(|s| (j, left + s.0 as f64 * per_pixel, left + s.1 as f64 * per_pixel)));
        }
        let targets: Vec<Box5> =
            spans.iter().map(|&(j, x0, x1)| [x0 as f32, boxes[j][1], x1 as f32, boxes[j][3], 0.0]).collect();
        for (&(j, x0, x1), (text, conf)) in spans.iter().zip(math.read(gray, &targets, self.threads)?) {
            let formula = pyext::strip(&text);
            // the reading must be one formula: the line keeps its own prose
            if conf < MATH_MIN_CONF
                || formula.matches('$').count() != 2
                || !(formula.starts_with('$') && formula.ends_with('$'))
                || !(tagger.accept_plain || has_math(formula))
            {
                continue;
            }
            let line = &mut out[j];
            line.tokens.iter_mut().for_each(|t| *t = t.spelled(&self.rec.vocab));
            line.tokens = splice(&line.tokens, x0, x1, formula);
            line.text.clear();
            line.tokens.iter().for_each(|t| t.push_to(&mut line.text));
        }
        Ok(())
    }

    /// Per line box and its text-layer tokens: by how much its recognizer finds
    /// the text less likely than its own reading (`None` for a line read as
    /// math), its confidence in its own reading, and its name.
    pub fn layer_gaps(&self, gray: &Gray, boxes: &[Box5], tokens: &[Vec<Token>]) -> Result<Vec<Gap>> {
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        let dark = self.darkness(gray, boxes);
        let (crops, tall) = self.crops(gray, boxes, dark.as_deref());
        let routes = self.line_groups(&crops)?;
        let name = |r: Reader| match r {
            Reader::Group(g) => self.groups[g].0.as_str(),
            _ => "base",
        };
        let mut out: Vec<Gap> =
            routes.iter().map(|r| Gap { gap: Some(f64::INFINITY), conf: 0.0, group: name(r.0).to_owned() }).collect();
        let mut math_lines = Vec::new();
        let mut owners = Vec::new();
        let mut items = Vec::new();
        let readers = std::iter::once(Reader::Base).chain((0..self.groups.len()).map(Reader::Group));
        for reader in readers {
            let recognizer = match reader {
                Reader::Group(g) => &self.groups[g].1,
                _ => &self.rec,
            };
            let rtl = name(reader) == "rtl";
            let texts: Vec<String> = tokens.iter().map(|t| layer_text(t, rtl)).collect();
            let lines: Vec<usize> = (0..boxes.len())
                .filter(|&j| routes[j].0 == reader || (!routes[j].1 && writes(&texts[j], &recognizer.vocab)))
                .collect();
            if lines.is_empty() {
                continue;
            }
            let source = match (reader, &tall) {
                (Reader::Base, Some(tall)) => tall,
                _ => &crops,
            };
            let wide: Vec<Ink> =
                lines
                    .iter()
                    .map(|&j| {
                        if recognizer.xscale == 1.0 { source[j].clone() } else { widen(&source[j], recognizer.xscale) }
                    })
                    .collect();
            let (x, w) = pad_batch(&wide.iter().collect::<Vec<_>>());
            let mut result = recognizer.session.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?;
            let (ids, lengths, logits) = (result.i64(0), result.i64(1), result.f32(2));
            let classes = logits.shape[2];
            let dollar = recognizer.vocab.id("$").map(|d| d as i64);
            for (k, &j) in lines.iter().enumerate() {
                let ids = &ids.at(k)[..lengths.data[k] as usize];
                if dollar.is_some_and(|d| ids.contains(&d)) {
                    math_lines.push(j);
                    continue;
                }
                let (blank, top): (Vec<f32>, Vec<_>) =
                    (0..ids.len()).map(|t| top_k(&logits.at(k)[t * classes..(t + 1) * classes])).unzip();
                let peaks: Vec<f32> =
                    character_frames(ids).iter().map(|&t| exp_f32(blank[t].max(top[t][0].0))).collect();
                let conf = if peaks.is_empty() { 0.0 } else { mean_f32(&peaks) as f64 };
                owners.push((j, conf, name(reader)));
                items.push(Alignment { blank, top, targets: target_ids(&texts[j], &recognizer.vocab, rtl) });
            }
        }
        for ((j, conf, group), gap) in owners.into_iter().zip(forced_gaps(&items)) {
            if out[j].gap.is_some_and(|g| gap < g) {
                out[j] = Gap { gap: Some(gap), conf, group: group.to_owned() };
            }
        }
        for j in math_lines {
            out[j] = Gap { gap: None, conf: 0.0, group: name(routes[j].0).to_owned() };
        }
        Ok(out)
    }

    /// Reading order of the lines, and the layout heads' logits when there are
    /// two lines or more. `image`: the page and the lines' boxes on it.
    pub fn reading_order(
        &self,
        boxes: &[Box5],
        texts: &[String],
        size: (f64, f64),
        image: Option<(&Gray, &[Box5])>,
        table_heads: bool,
    ) -> Result<(Vec<usize>, Option<Layout>)> {
        let n = boxes.len();
        let Some(session) = self.order.as_ref().filter(|_| n >= 2) else {
            return Ok((order::xycut(boxes), None));
        };
        let features = order::line_features(boxes, size, texts);
        let mask = Tensor::new(&[1, n], vec![true; n]);
        let mut feed = vec![("feats", Input::F32(&features)), ("mask", Input::Bool(&mask))];
        let (thumbs, has_image);
        if let Some((h, w)) = self.thumbs {
            thumbs = match image {
                Some((gray, boxes)) => line_thumbs(gray, boxes, h, w),
                None => Tensor::zeros(&[1, n, 1, h, w]),
            };
            has_image = Tensor::new(&[1, n], vec![f32::from(u8::from(image.is_some())); n]);
            feed.push(("thumbs", Input::F32(&thumbs)));
            feed.push(("has_img", Input::F32(&has_image)));
        }
        let mut out = session.run(&feed)?;
        if out.len() < 3 {
            return Err("order.onnx: a model without layout heads is not supported".into());
        }
        let squeeze = |t: Tensor<f32>| Tensor::new(&t.shape[1..], t.data);
        let before = squeeze(out.f32(0));
        let layout = Layout {
            class: squeeze(out.f32(1)),
            same: squeeze(out.f32(2)),
            table: (out.len() > 3 && table_heads).then(|| squeeze(out.f32(3))),
        };
        Ok((order::blocks_order(&before, &layout.same, boxes, &layout.class), Some(layout)))
    }
}

/// How well a text layer's line agrees with the page, by one recognizer.
#[derive(Clone, Debug)]
pub struct Gap {
    pub gap: Option<f64>,
    pub conf: f64,
    pub group: String,
}

/// Thumbnails of the lines with a quarter of a line height above and below.
fn line_thumbs(gray: &Gray, boxes: &[Box5], th: usize, tw: usize) -> Tensor<f32> {
    let mut out = Tensor::zeros(&[1, boxes.len(), 1, th, tw]);
    for (i, b) in boxes.iter().enumerate() {
        let [x0, y0, x1, y1] = [b[0], b[1], b[2], b[3]].map(f64::from);
        let h = (y1 - y0).max(2.0);
        let (top, bottom) = ((y0 - 0.25 * h).max(0.0) as i64, (y1 + 0.25 * h).min(gray.h as f64) as i64);
        let (left, right) = (x0.max(0.0) as i64, x1.min(gray.w as f64) as i64);
        if bottom - top < 2 || right - left < 1 {
            continue;
        }
        let crop = gray.crop(left as usize, top as usize, right as usize, bottom as usize);
        let w = ((crop.w * th) as f64 / crop.h as f64).round_ties_even() as usize;
        let small = resize_linear(&crop, w.clamp(1, tw), th);
        for y in 0..th {
            let at = (i * th + y) * tw;
            for (o, &v) in out.data[at..].iter_mut().zip(small.row(y)) {
                *o = ((255.0 - v as f64) / 255.0) as f32;
            }
        }
    }
    out
}
