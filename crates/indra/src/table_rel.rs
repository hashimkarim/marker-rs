//! Table structure from word relations: a model gives, for every pair of words
//! of a table, whether they share a cell, a row or a column.

use std::path::Path;
use std::sync::LazyLock;

use imgops::{Gray, Image, resize_area, resize_linear};
use pyext::{
    category, exp_f32, html_escape_text, is_alpha, is_digit, is_latin_named, is_lower, is_upper, mean_f32, median_f32,
    strip,
};
use regex::Regex;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::layout::union;
use crate::order::{cluster, heights};
use crate::session::{Input, Session, Tensor};
use crate::token::{Token, decode, is_blank, unspliced};
use crate::vocab::Vocab;
use crate::{Box5, Result};

const N_WORD_FEATURES: usize = 33;
const N_SPLIT_FEATURES: usize = 8;
const N_FEATURES: usize = N_WORD_FEATURES + N_SPLIT_FEATURES;
const SPLIT_TEXT_PX: f64 = 12.0;
const SPLIT_MAX_SIDE: f64 = 1024.0;

pub struct TableModels {
    relations: Session,
    n_vocab: usize,
    split: Option<Session>,
    refine: Option<Session>,
    /// tables of text layers are read by the model too
    pub for_layers: bool,
}

impl TableModels {
    pub fn load(dir: &Path, threads: usize, meta: &Value) -> Result<Option<TableModels>> {
        let Some(relations) = Session::optional(&dir.join("tsr_rel.onnx"), threads)? else { return Ok(None) };
        let features = relations.inputs.iter().find(|i| i.0 == "feat").and_then(|i| i.1.last().copied());
        if features != Some(N_FEATURES as i64) || !relations.has_input("wid") {
            return Err("tsr_rel.onnx: only a model with split features and word ids is supported".into());
        }
        if meta["tsr_rel_span"] != "rel2" {
            return Err("meta.json: only tsr_rel_span \"rel2\" is supported".into());
        }
        Ok(Some(TableModels {
            n_vocab: relations.metadata_n_vocab,
            relations,
            split: Session::optional(&dir.join("tsr_split.onnx"), threads)?,
            refine: Session::optional(&dir.join("tsr_refine.onnx"), threads)?,
            for_layers: meta["tsr_rel_layer"].as_bool().unwrap_or(true),
        }))
    }
}

struct Word {
    b: [f64; 4],
    text: String,
    line: usize,
    /// index in its line, and the words of its line
    place: (usize, usize),
}

/// The words of table lines, cut at the recognizer's spaces.
fn words_of(lines: &[(Box5, Vec<Token>)], vocab: &Vocab, rtl: bool) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    for (line, (b, tokens)) in lines.iter().enumerate() {
        let h = ((b[3] - b[1]) as f64).max(1.0);
        let first = out.len();
        for word in tokens.split(|t| is_blank(t, vocab)).filter(|w| !w.is_empty()) {
            let text = decode(word, vocab, rtl);
            let text = strip(&text);
            if text.is_empty() {
                continue;
            }
            let left = word.iter().map(|t| t.x).fold(f64::INFINITY, f64::min);
            let right = word.iter().map(|t| t.x).fold(f64::NEG_INFINITY, f64::max);
            let (mut x0, mut x1) = ((b[0] as f64).max(left - 0.35 * h), (b[2] as f64).min(right + 0.35 * h));
            if x1 <= x0 {
                (x0, x1) = (left - 0.3 * h, right + 0.3 * h);
            }
            let place = (out.len() - first, 0);
            out.push(Word { b: [x0, b[1] as f64, x1, b[3] as f64], text: text.to_owned(), line, place });
        }
        let n = out.len() - first;
        out[first..].iter_mut().for_each(|w| w.place.1 = n);
    }
    out
}

/// 0/1 ink of the table's region of the page.
struct Region {
    ink: Image<u8>,
    /// sums of the ink above and left of each corner
    sums: Vec<i32>,
    x: usize,
    y: usize,
}

impl Region {
    fn new(gray: &Gray, x: usize, y: usize, x1: usize, y1: usize) -> Region {
        let crop = gray.crop(x, y, x1, y1);
        let ink = Image::from_vec(crop.w, crop.h, crop.data.iter().map(|&v| u8::from(v < 128)).collect());
        let stride = ink.w + 1;
        let mut sums = vec![0; stride * (ink.h + 1)];
        for r in 0..ink.h {
            let mut row = 0;
            for (c, &v) in ink.row(r).iter().enumerate() {
                row += v as i32;
                sums[(r + 1) * stride + c + 1] = sums[r * stride + c + 1] + row;
            }
        }
        Region { ink, sums, x, y }
    }

    /// Share of ink in a strip of the page.
    fn strip(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        let (w, h) = (self.ink.w as f32, self.ink.h as f32);
        let (ox, oy) = (self.x as f32, self.y as f32);
        let c0 = (x0 - ox).floor().clamp(0.0, w) as i64;
        let r0 = (y0 - oy).floor().clamp(0.0, h) as i64;
        let c1 = (x1 - ox).ceil().clamp(0.0, w) as i64;
        let r1 = (y1 - oy).ceil().clamp(0.0, h) as i64;
        let area = (c1 - c0) * (r1 - r0);
        if area <= 0 {
            return 0.0;
        }
        let sum = |r: i64, c: i64| self.sums[r as usize * (self.ink.w + 1) + c as usize];
        ((sum(r1, c1) - sum(r0, c1) - sum(r1, c0) + sum(r0, c0)) as f64 / area as f64) as f32
    }

    /// The horizontal rule in rows [y0, y1) that covers 70% of [x0, x1): its
    /// left and right end.
    fn rule(&self, x0: f64, x1: f64, y0: f64, y1: f64) -> Option<(f64, f64)> {
        let (ox, oy) = (self.x as i64, self.y as i64);
        let r0 = (y0 as i64 - oy).max(0);
        let r1 = (y1.ceil() as i64 - oy).min(self.ink.h as i64);
        let c0 = (x0 as i64 - ox).max(0);
        let c1 = (x1.ceil() as i64 - ox).min(self.ink.w as i64);
        if r1 <= r0 || c1 - c0 < 2 {
            return None;
        }
        let (r0, r1, c0, c1) = (r0 as usize, r1 as usize, c0 as usize, c1 as usize);
        let count = |r: usize| self.ink.row(r)[c0..c1].iter().map(|&v| v as usize).sum::<usize>();
        let mut best = r0;
        for r in r0..r1 {
            if count(r) > count(best) {
                best = r;
            }
        }
        if (count(best) as f64 / (c1 - c0) as f64) < 0.7 {
            return None;
        }
        // rules can be thin or slanted: a band of 3 rows
        let rows = best.saturating_sub(1)..(best + 2).min(self.ink.h);
        let is_ink = |c: usize| rows.clone().any(|r| self.ink.row(r)[c] != 0);
        let middle = (c0 + c1) / 2;
        if !is_ink(middle) {
            return None;
        }
        let left = (0..middle).rev().find(|&c| !is_ink(c)).map_or(0, |c| c + 1);
        let right = (middle + 1..self.ink.w).find(|&c| !is_ink(c)).unwrap_or(self.ink.w);
        Some(((left + self.x) as f64, (right + self.x) as f64))
    }
}

/// The first 33 features of each word: its place in the table, its text, the
/// gaps to its neighbours and the ruling lines around it.
fn word_features(words: &[Word], boxes: &[Box5], gray: &Gray, table: [f32; 4], out: &mut [f32]) {
    let hs: Vec<f32> = boxes.iter().map(|b| (b[3] - b[1]).max(1.0)).collect();
    let hm = median_f32(&heights(boxes));
    let [tx0, ty0, tx1, ty1] = table.map(f64::from);
    let (tw, th) = ((tx1 - tx0).max(1.0), (ty1 - ty0).max(1.0));
    for (i, (w, f)) in words.iter().zip(out.as_chunks_mut::<N_FEATURES>().0).enumerate() {
        let [x0, y0, x1, y1, _] = boxes[i];
        f[0] = (x0 - table[0]) / tw as f32;
        f[1] = (y0 - table[1]) / th as f32;
        f[2] = (x1 - table[0]) / tw as f32;
        f[3] = (y1 - table[1]) / th as f32;
        f[4] = (x0 - table[0]) / hm / 50.0;
        f[5] = (y0 - table[1]) / hm / 50.0;
        f[6] = (x1 - x0) / hm / 20.0;
        f[7] = hs[i] / hm;
        let length = pyext::len(&w.text);
        let flag = |b: bool| f32::from(u8::from(b));
        let share = |test: &dyn Fn(char) -> bool| {
            (w.text.chars().filter(|&c| test(c)).count() as f64 / length.max(1) as f64) as f32
        };
        f[8] = ((length as f64).ln_1p() / 4.0) as f32;
        f[9] = share(&is_digit);
        f[10] = share(&is_alpha);
        f[11] = share(&is_upper);
        f[12] = share(&|c| category(c).starts_with('P'));
        f[13] = share(&|c| category(c).starts_with('S'));
        f[14] = flag(w.text.starts_with(is_digit));
        f[15] = flag(w.text.ends_with(':'));
        let (pos, n) = w.place;
        f[16] = (pos as f64 / (n - 1).max(1) as f64) as f32;
        f[17] = flag(pos == 0);
        f[18] = flag(pos + 1 == n);
        let h = hs[i];
        f[19] = if pos > 0 { ((x0 - boxes[i - 1][2]) / h).min(10.0) / 10.0 } else { 1.0 };
        f[20] = if pos + 1 < n { ((boxes[i + 1][0] - x1) / h).min(10.0) / 10.0 } else { 1.0 };
        f[25] = flag(w.text.chars().any(|c| c > '\u{2E7F}'));
    }
    let m = hs.iter().copied().fold(0.0, f32::max) as f64;
    let (ox, oy) = (((tx0 - m) as i64).max(0), ((ty0 - m) as i64).max(0));
    let ex = ((tx1 + m).ceil() as i64).min(gray.w as i64);
    let ey = ((ty1 + m).ceil() as i64).min(gray.h as i64);
    if ex <= ox || ey <= oy {
        return;
    }
    let region = Region::new(gray, ox as usize, oy as usize, ex as usize, ey as usize);
    for (i, f) in out.as_chunks_mut::<N_FEATURES>().0.iter_mut().enumerate() {
        let ([x0, y0, x1, y1, _], h) = (boxes[i], hs[i]);
        f[21] = region.strip(x0, y0 - 0.45 * h, x1, y0 - 0.1 * h);
        f[22] = region.strip(x0, y1 + 0.1 * h, x1, y1 + 0.45 * h);
        f[23] = region.strip(x0 - 0.5 * h, y0, x0 - 0.1 * h, y1);
        f[24] = region.strip(x1 + 0.1 * h, y0, x1 + 0.5 * h, y1);
        f[32] = 1.0;
        let bands = [(y1 + 0.05 * h, y1 + 0.8 * h), (y0 - 0.8 * h, y0 - 0.05 * h)];
        for (k, (lo, hi)) in bands.into_iter().enumerate() {
            if let Some((left, right)) = region.rule(x0 as f64, x1 as f64, lo as f64, hi as f64) {
                f[26 + 3 * k] = 1.0;
                f[27 + 3 * k] = ((x0 as f64 - left) / tw).min(1.0) as f32;
                f[28 + 3 * k] = ((right - x1 as f64) / tw).min(1.0) as f32;
            }
        }
    }
}

/// Row separator, column separator and header probabilities of a table crop.
struct SplitMaps {
    /// row separators, column separators by column, headers
    maps: [Image<f32>; 3],
    scale: f64,
    origin: (f64, f64),
}

fn split_maps(session: &Session, gray: &Gray, table: [f32; 4], line_height: f64) -> Result<Option<SplitMaps>> {
    let m = 1.5 * line_height;
    let [x0, y0, x1, y1] = table.map(f64::from);
    let (x0, y0) = (((x0 - m) as i64).max(0), ((y0 - m) as i64).max(0));
    let x1 = ((x1 + m).ceil() as i64).min(gray.w as i64);
    let y1 = ((y1 + m).ceil() as i64).min(gray.h as i64);
    if x1 <= x0 || y1 <= y0 {
        return Ok(None);
    }
    let crop = gray.crop(x0 as usize, y0 as usize, x1 as usize, y1 as usize);
    let side = crop.w.max(crop.h) as f64;
    let mut scale = SPLIT_TEXT_PX / line_height.max(1.0);
    if side * scale > SPLIT_MAX_SIDE {
        scale = SPLIT_MAX_SIDE / side;
    }
    let size = |n: usize| crate::detect::size(n as f64 * scale);
    let (nw, nh) = (size(crop.w), size(crop.h));
    if nw.min(nh) < 16 {
        return Ok(None);
    }
    let small = if scale < 1.0 { resize_area(&crop, nw, nh) } else { resize_linear(&crop, nw, nh) };
    let (pw, ph) = (nw.next_multiple_of(32), nh.next_multiple_of(32));
    let mut x = Tensor::zeros(&[1, 1, ph, pw]);
    for y in 0..nh {
        for (o, &v) in x.data[y * pw..].iter_mut().zip(small.row(y)) {
            *o = 1.0 - v as f32 / 255.0;
        }
    }
    let logits = session.run(&[("x", Input::F32(&x))])?.f32(0);
    let (h, w) = (logits.shape[2], logits.shape[3]);
    let (vw, vh) = (nw.div_ceil(2), nh.div_ceil(2));
    let prob = |c: usize, x: usize, y: usize| 1.0 / (1.0 + exp_f32(-logits.data[(c * h + y) * w + x]));
    let map = |c: usize| Image::from_vec(vw, vh, (0..vw * vh).map(|i| prob(c, i % vw, i / vw)).collect());
    let turned = Image::from_vec(vh, vw, (0..vw * vh).map(|i| prob(1, i / vh, i % vh)).collect());
    Ok(Some(SplitMaps { maps: [map(0), turned, map(2)], scale: scale / 2.0, origin: (x0 as f64, y0 as f64) }))
}

/// The highest mean of the map over columns [lo, hi) on any of 8 rows spread
/// over [a, b]. `sums`: the map's row sums, one column wider.
fn band(sums: &Image<f32>, a: f32, b: f32, lo: f32, hi: f32) -> f32 {
    let (w, h) = (sums.w - 1, sums.h as f32);
    let c0 = lo.floor().clamp(0.0, w as f32) as usize;
    let c1 = (hi.ceil().clamp(0.0, w as f32) as usize).max((c0 + 1).min(w));
    let mut best = f64::NEG_INFINITY;
    for k in 0..8 {
        let t = (k as f32 + 0.5) / 8.0;
        let r = (a + (b - a) * t).floor();
        let v = if r >= 0.0 && r < h && c1 > c0 {
            let row = sums.row(r as usize);
            (row[c1] - row[c0]) as f64 / (c1 - c0) as f64
        } else {
            0.0
        };
        best = best.max(v);
    }
    best as f32
}

/// The last 8 features of each word, from the separator maps.
fn split_features(boxes: &[Box5], maps: &SplitMaps, out: &mut [f32]) {
    let [rows, cols, head] = &maps.maps.each_ref().map(|map| {
        let mut sums = Image::new(map.w + 1, map.h, 0f32);
        for y in 0..map.h {
            let mut sum = 0f32;
            for (o, &v) in sums.row_mut(y)[1..].iter_mut().zip(map.row(y)) {
                sum += v;
                *o = sum;
            }
        }
        sums
    });
    let (s, ox, oy) = (maps.scale as f32, maps.origin.0 as f32, maps.origin.1 as f32);
    for (b, f) in boxes.iter().zip(out.as_chunks_mut::<N_FEATURES>().0) {
        let (x0, x1) = ((b[0] - ox) * s, (b[2] - ox) * s);
        let (y0, y1) = ((b[1] - oy) * s, (b[3] - oy) * s);
        let h = (y1 - y0).max(1.0);
        let f = &mut f[N_WORD_FEATURES..];
        f[0] = band(rows, y1 - 0.1 * h, y1 + 0.8 * h, x0, x1);
        f[1] = band(rows, y0 - 0.8 * h, y0 + 0.1 * h, x0, x1);
        f[2] = band(cols, x0 - 2.0 * h, x0 + 0.1 * h, y0, y1);
        f[3] = band(cols, x1 - 0.1 * h, x1 + 2.0 * h, y0, y1);
        f[4] = band(rows, y0 + 0.3 * h, y1 - 0.3 * h, x0, x1);
        f[5] = band(cols, x0 + 0.2 * h, x1 - 0.2 * h, y0, y1);
        f[6] = band(head, y0, y1, x0, x1);
        f[7] = 1.0;
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Hashed word id; 0 for a word with a letter outside the Latin script.
fn word_id(text: &str, n_vocab: usize) -> i64 {
    let lower = text.nfkc().collect::<String>().to_lowercase();
    if lower.chars().any(|c| is_alpha(c) && !is_latin_named(c)) {
        return 0;
    }
    let word: String = lower.chars().map(|c| if category(c) == "Nd" { '0' } else { c }).collect();
    (crc32(word.as_bytes()) as usize % (n_vocab - 1) + 1) as i64
}

/// The word text features of the tag refiner.
fn refine_features(text: &str) -> [f32; 13] {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[(\[]?[-+−–]?[$€£¥]?[(\[]?\d[\d,.\s]*[%)\]]*\*{0,3}$").unwrap());
    const DASHES: [&str; 12] = ["-", "–", "—", "−", "n/a", "na", "nd", "n.a.", "nr", "…", "...", "·"];
    const MARKS: [&str; 8] = ["*", "**", "***", "†", "‡", "§", "¶", "#"];
    let text: String = text.nfkc().collect();
    let s = strip(&text);
    if s.is_empty() {
        return [0.0; 13];
    }
    let n = pyext::len(s);
    let digits = s.chars().filter(|&c| is_digit(c)).count();
    let letters: Vec<char> = s.chars().filter(|&c| is_alpha(c)).collect();
    let flag = |b: bool| f32::from(u8::from(b));
    [
        flag(digits > 0),
        (digits as f64 / n as f64) as f32,
        (letters.len() as f64 / n as f64) as f32,
        flag(NUMBER.is_match(s)),
        flag(letters.first().is_some_and(|&c| is_upper(c))),
        flag(letters.len() >= 2 && letters.iter().all(|&c| is_upper(c))),
        ((n as f64).ln_1p() / 3.0) as f32,
        flag(s.ends_with(':')),
        flag(s.contains('%')),
        flag(s.contains(['$', '€', '£', '¥'])),
        flag(s.contains(['(', ')', '[', ']'])),
        flag(DASHES.contains(&s.to_lowercase().as_str())),
        flag(MARKS.contains(&s) || (n == 1 && letters.len() == 1 && is_lower(letters[0]))),
    ]
}

/// HTML of one table block from its lines on the page, or `None` for fewer than
/// two rows and columns. `rtl`: the page reads right to left.
pub fn read_table(
    models: &TableModels,
    gray: &Gray,
    lines: &[(Box5, &[Token])],
    vocab: &Vocab,
    rtl: bool,
) -> Result<Option<String>> {
    let lines: Vec<(Box5, Vec<Token>)> = lines.iter().map(|(b, t)| (*b, unspliced(t))).collect();
    let mut words = words_of(&lines, vocab, rtl);
    if words.len() < 2 {
        return Ok(None);
    }
    let mirrored;
    let mut gray = gray;
    if rtl {
        // read as a left-to-right table on the mirrored page
        mirrored = gray.flip_horizontal();
        let w = gray.w as f64;
        gray = &mirrored;
        for word in &mut words {
            let [x0, y0, x1, y1] = word.b;
            word.b = [w - x1, y0, w - x0, y1];
        }
        words.sort_by(|a, b| a.line.cmp(&b.line).then(a.b[0].total_cmp(&b.b[0])));
        for i in 0..words.len() {
            words[i].place.0 = if i > 0 && words[i - 1].line == words[i].line { words[i - 1].place.0 + 1 } else { 0 };
        }
    }
    let n = words.len();
    let boxes: Vec<Box5> =
        words.iter().map(|w| [w.b[0] as f32, w.b[1] as f32, w.b[2] as f32, w.b[3] as f32, 0.0]).collect();
    let table = union(boxes.iter());
    let mut features = Tensor::zeros(&[1, n, N_FEATURES]);
    word_features(&words, &boxes, gray, table, &mut features.data);
    let line_height = median_f32(&heights(&boxes));
    if let Some(session) = &models.split
        && let Some(maps) = split_maps(session, gray, table, line_height as f64)?
    {
        split_features(&boxes, &maps, &mut features.data);
    }
    let unit = line_height.max(1.0);
    let place = Tensor::new(
        &[1, n, 4],
        boxes
            .iter()
            .flat_map(|b| [b[0] - table[0], b[1] - table[1], b[2] - table[0], b[3] - table[1]].map(|v| v / unit))
            .collect(),
    );
    let ids = Tensor::new(&[1, n], words.iter().map(|w| word_id(&w.text, models.n_vocab)).collect());
    let mut out = models.relations.run(&[
        ("feat", Input::F32(&features)),
        ("box", Input::F32(&place)),
        ("wid", Input::I64(&ids)),
    ])?;
    let pair = out.f32(0);
    let mut tags = out.f32(1);
    if let Some(refine) = &models.refine {
        let text = Tensor::new(&[1, n, 13], words.iter().flat_map(|w| refine_features(&w.text)).collect());
        tags = refine
            .run(&[
                ("pair", Input::F32(&pair)),
                ("tag", Input::F32(&tags)),
                ("box", Input::F32(&place)),
                ("feat", Input::F32(&features)),
                ("tfeat", Input::F32(&text)),
            ])?
            .f32(1);
    }
    Ok(structure(&pair.data, &tags.data, &boxes, &words).and_then(|s| s.html(&words)))
}

/// [`cluster`] run on each connected component of the positive pairs.
fn cluster_sparse(logits: &[f32], n: usize) -> Vec<Vec<usize>> {
    let mut component: Vec<usize> = (0..n).collect();
    fn root(component: &mut [usize], mut i: usize) -> usize {
        while component[i] != i {
            component[i] = component[component[i]];
            i = component[i];
        }
        i
    }
    for i in 0..n {
        for j in i + 1..n {
            if logits[i * n + j] > 0.0 {
                let (a, b) = (root(&mut component, i), root(&mut component, j));
                component[a.max(b)] = a.min(b);
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        groups[root(&mut component, i)].push(i);
    }
    let mut out = Vec::new();
    for members in groups.into_iter().filter(|g| !g.is_empty()) {
        if members.len() <= 2 {
            out.push(members);
            continue;
        }
        let part: Vec<f32> = members.iter().flat_map(|&i| members.iter().map(move |&j| logits[i * n + j])).collect();
        out.extend(cluster(&part, members.len()).into_iter().map(|g| g.into_iter().map(|k| members[k]).collect()));
    }
    out
}

/// [m, m] mean logit between every two groups.
fn mean_logits(logits: &[f32], n: usize, groups: &[Vec<usize>]) -> Vec<f32> {
    let m = groups.len();
    let mut out = vec![0f32; m * m];
    for (a, rows) in groups.iter().enumerate() {
        for (b, cols) in groups.iter().enumerate().filter(|(b, _)| *b != a) {
            let sum: f64 = rows.iter().flat_map(|&i| cols.iter().map(move |&j| logits[i * n + j] as f64)).sum();
            out[a * m + b] = (sum / (rows.len() * cols.len()) as f64) as f32;
        }
    }
    out
}

struct Cell {
    rows: (usize, usize),
    cols: (usize, usize),
    words: Vec<usize>,
}

struct Structure {
    cells: Vec<Cell>,
    header_rows: usize,
    outside: Vec<usize>,
    size: (usize, usize),
}

/// Rows or columns of cells in page order, and per cell the run of them that it
/// spans: those around its own with a positive mean logit.
fn bands(
    logits: &[f32],
    n: usize,
    cells: &[Vec<usize>],
    center: impl Fn(usize) -> f32,
) -> (usize, Vec<(usize, usize)>) {
    let m = cells.len();
    let mean = mean_logits(logits, n, cells);
    let mut groups = cluster_sparse(&mean, m);
    let middle = |g: &Vec<usize>| median_f32(&g.iter().map(|&c| center(c)).collect::<Vec<_>>());
    groups.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let positive = |c: usize, g: &Vec<usize>| {
        // numpy adds these columns one by one
        g.iter().map(|&k| mean[c * m + k]).fold(0f32, |s, v| s + v) / g.len() as f32 > 0.0
    };
    let spans = (0..m)
        .map(|c| {
            let own = groups.iter().position(|g| g.contains(&c)).unwrap();
            let (mut lo, mut hi) = (own, own);
            while lo > 0 && positive(c, &groups[lo - 1]) {
                lo -= 1;
            }
            while hi + 1 < groups.len() && positive(c, &groups[hi + 1]) {
                hi += 1;
            }
            (lo, hi)
        })
        .collect();
    (groups.len(), spans)
}

/// Cells, rows and columns from the model's logits: pair [3, N, N] (same cell,
/// row, column) and tags [N, 2] (header, outside the table).
fn structure(pair: &[f32], tags: &[f32], boxes: &[Box5], words: &[Word]) -> Option<Structure> {
    let n = boxes.len();
    let (outside, keep): (Vec<usize>, Vec<usize>) = (0..n).partition(|&i| tags[2 * i + 1] > 0.0);
    if keep.len() < 2 {
        return None;
    }
    let same = |which: usize| &pair[which * n * n..(which + 1) * n * n];
    let part: Vec<f32> = keep.iter().flat_map(|&i| keep.iter().map(move |&j| same(0)[i * n + j])).collect();
    let cells: Vec<Vec<usize>> =
        cluster_sparse(&part, keep.len()).into_iter().map(|c| c.into_iter().map(|k| keep[k]).collect()).collect();
    let extents: Vec<[f32; 4]> = cells.iter().map(|c| union(c.iter().map(|&i| &boxes[i]))).collect();
    let (n_rows, row_spans) = bands(same(1), n, &cells, |c| (extents[c][1] + extents[c][3]) / 2.0);
    let (n_cols, col_spans) = bands(same(2), n, &cells, |c| (extents[c][0] + extents[c][2]) / 2.0);
    let mut cells: Vec<Cell> = cells
        .into_iter()
        .zip(row_spans.into_iter().zip(col_spans))
        .map(|(words, (rows, cols))| Cell { rows, cols, words })
        .collect();
    let mut head = vec![0f64; n_rows];
    for c in &cells {
        let logits: Vec<f32> = c.words.iter().map(|&i| tags[2 * i]).collect();
        head[c.rows.0] = head[c.rows.0].max(mean_f32(&logits) as f64);
    }
    let header_rows = head[..n_rows - 1].iter().take_while(|&&v| v > 0.0).count();
    // a body row with one worded cell away from the first column is a section
    // row: it spans the table
    if n_cols >= 3 {
        for r in header_rows..n_rows {
            let mut inside = cells.iter_mut().filter(|c| c.rows.0 <= r && r <= c.rows.1);
            if let (Some(c), None) = (inside.next(), inside.next())
                && c.rows.0 == c.rows.1
                && c.cols.0 > 0
                && c.words.iter().any(|&i| words[i].text.contains(is_alpha))
            {
                c.cols = (0, n_cols - 1);
            }
        }
    }
    Some(Structure { cells, header_rows, outside, size: (n_rows, n_cols) })
}

impl Structure {
    /// The table as HTML; words outside it come before it as text.
    fn html(&self, words: &[Word]) -> Option<String> {
        static LEADERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\s+[.·…]+)+$").unwrap());
        let (n_rows, n_cols) = self.size;
        if n_rows < 2 && n_cols < 2 {
            return None;
        }
        struct Placed {
            at: (usize, usize),
            size: (usize, usize),
            words: Vec<usize>,
        }
        let mut taken: Vec<Option<usize>> = vec![None; n_rows * n_cols];
        let mut placed: Vec<Placed> = Vec::new();
        for c in &self.cells {
            let ((r0, mut r1), (c0, mut c1)) = (c.rows, c.cols);
            let slots = |r1: usize, c1: usize| {
                (r0..=r1).flat_map(move |r| (c0..=c1).map(move |c| r * n_cols + c)).collect::<Vec<_>>()
            };
            if slots(r1, c1).iter().any(|&s| taken[s].is_some()) {
                (r1, c1) = (r0, c0); // overlapping spans: its own slot only
                if let Some(other) = taken[r0 * n_cols + c0] {
                    placed[other].words.extend(&c.words);
                    continue;
                }
            }
            for s in slots(r1, c1) {
                taken[s] = Some(placed.len());
            }
            placed.push(Placed { at: (r0, c0), size: (r1 - r0 + 1, c1 - c0 + 1), words: c.words.clone() });
        }
        let text = |ids: &[usize]| {
            let mut ids = ids.to_vec();
            ids.sort_by(|&i, &j| words[i].line.cmp(&words[j].line).then(words[i].b[0].total_cmp(&words[j].b[0])));
            let joined = ids.iter().map(|&i| words[i].text.as_str()).collect::<Vec<_>>().join(" ");
            let short = LEADERS.replace(&joined, "");
            if short.is_empty() { joined.clone() } else { short.into_owned() }
        };
        let mut out = String::new();
        if !self.outside.is_empty() {
            out = text(&self.outside) + "\n\n";
        }
        out.push_str("<table>");
        for r in 0..n_rows {
            let tag = if r < self.header_rows { "th" } else { "td" };
            out.push_str("\n<tr>");
            for c in 0..n_cols {
                match taken[r * n_cols + c].map(|k| &placed[k]) {
                    None => out += &format!("<{tag}></{tag}>"),
                    Some(cell) if cell.at == (r, c) => {
                        out += &format!("<{tag}");
                        for (name, n) in [("rowspan", cell.size.0), ("colspan", cell.size.1)] {
                            if n > 1 {
                                out += &format!(" {name}=\"{n}\"");
                            }
                        }
                        out += &format!(">{}</{tag}>", html_escape_text(&text(&cell.words)));
                    }
                    Some(_) => {}
                }
            }
            out.push_str("</tr>");
        }
        Some(out + "\n</table>")
    }
}
