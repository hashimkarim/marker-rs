//! PP-FormulaNet plus-M, in the smaller form that MinerU published: with 8-bit
//! weights, and a decoder that also guesses the next four tokens and checks
//! them all in its next step. Its answer is that of one token at a time.

use std::path::Path;

use imgops::{Filter, Gray, Image, resize_pillow, thumbnail};
use indra::{Folder, Input, Result, Session, Tensor};

use crate::latex::{self, Tokens};

/// The model takes formulas as squares of this many pixels.
const SIDE: usize = 384;
const LAYERS: usize = 6;
const HEADS: usize = 16;
const HEAD_DIM: usize = 32;
/// The tokens that the decoder guesses.
const GUESSES: usize = 4;
/// The model has no places for more.
const MAX_TOKENS: usize = 2560;
/// A reading that has repeated up to `LOOP` tokens for the last `LOOPS` will not
/// end. PaddleX lets it go on to the last place.
const LOOP: usize = 32;
const LOOPS: usize = 256;
/// The part of the image that is not white.
const INK: f64 = 200.0;

pub struct Reader {
    encoder: Session,
    decoder: Session,
    tokens: Tokens,
    cross: Vec<String>,
    past: Vec<String>,
}

/// The image without its margins.
fn crop_margin(image: &Gray) -> Gray {
    let (low, high) = image.data.iter().fold((255, 0), |(low, high), &v| (v.min(low), v.max(high)));
    if low >= high {
        return image.clone();
    }
    let is_ink = |v: u8| f64::from(v - low) / f64::from(high - low) * 255.0 < INK;
    let (mut x0, mut y0, mut x1, mut y1) = (image.w, image.h, 0, 0);
    for y in 0..image.h {
        for x in (0..image.w).filter(|&x| is_ink(image.row(y)[x])) {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    image.crop(x0, y0, x1, y1)
}

/// What the model sees of a formula: its ink in the middle of a black square.
pub fn input(image: &Gray) -> Tensor<f32> {
    let image = crop_margin(image);
    let long = |long: usize, short: usize| (SIDE as f64 * long as f64 / short as f64) as usize;
    let (w, h) = if image.w <= image.h { (SIDE, long(image.h, image.w)) } else { (long(image.w, image.h), SIDE) };
    let image = Image::from_vec(image.w, image.h, image.data.iter().map(|&v| [v]).collect());
    let large = resize_pillow(&image, w, h, Filter::Bilinear);
    let small = thumbnail(&Image::from_vec(w, h, large.data.into_iter().map(|[v]| v).collect()), SIDE);
    let (left, top) = (((SIDE - small.w) / 2) as i64, ((SIDE - small.h) / 2) as i64);
    let square = small.crop_padded(-left, -top, SIDE as i64 - left, SIDE as i64 - top, 0);
    let value = |v: u8| {
        let v = (f32::from(v) * (1.0f64 / 255.0) as f32 - 0.7931) / 0.1738;
        // the grey of three equal channels, as OpenCV adds them up
        v.mul_add(0.299, v.mul_add(0.114, v * 0.587))
    };
    Tensor::new(&[1, 1, SIDE, SIDE], square.data.into_iter().map(value).collect())
}

/// Whether a reading only repeats its last tokens.
fn is_loop(ids: &[usize]) -> bool {
    let last = &ids[ids.len().saturating_sub(LOOPS)..];
    last.len() == LOOPS && (1..=LOOP).any(|n| last[n..] == last[..LOOPS - n])
}

/// Keys or values with room for twice as many tokens.
fn grow(past: &Tensor<f32>) -> Tensor<f32> {
    let row = past.shape[2] * HEAD_DIM;
    let mut out = Tensor::zeros(&[1, HEADS, 2 * past.shape[2], HEAD_DIM]);
    for (new, old) in out.data.chunks_exact_mut(2 * row).zip(past.data.chunks_exact(row)) {
        new[..row].copy_from_slice(old);
    }
    out
}

const NAMES: [&str; 2] = ["encoder.onnx", "decoder.draft.k4.onnx"];

/// Makes the folder that [`Reader::load`] takes from the published files.
pub fn unpack(from: &Path, to: &Path) -> Result<()> {
    for name in NAMES {
        indra::unpack(&from.join(name), &to.join(name))?;
    }
    for name in latex::FILES {
        std::fs::copy(from.join(name), to.join(name))?;
    }
    Ok(())
}

impl Reader {
    pub fn load(dir: &Path, threads: usize) -> Result<Reader> {
        let models = Folder::load(dir, threads, |name| NAMES.contains(&name))?;
        let names = |prefix: &str| (0..2 * LAYERS).map(|i| format!("{prefix}_{}_{}", i / 2, i % 2)).collect();
        Ok(Reader {
            encoder: models.session(NAMES[0])?,
            decoder: models.session(NAMES[1])?,
            tokens: Tokens::load(dir)?,
            cross: names("encoder/cross"),
            past: names("past"),
        })
    }

    /// The LaTeX of an image of one formula; `None` if the reading has no end.
    pub fn read(&self, image: &Gray) -> Result<Option<String>> {
        if image.w == 0 || image.h == 0 {
            return Ok(None);
        }
        Ok(self.decode(&input(image))?.map(|ids| self.tokens.latex(&ids)))
    }

    fn decode(&self, image: &Tensor<f32>) -> Result<Option<Vec<usize>>> {
        let mut encoded = self.encoder.run(&[("encoder/image", Input::F32(image))])?;
        let cross: Vec<Tensor<f32>> = (0..2 * LAYERS).map(|i| encoded.f32(i)).collect();
        let mut past = vec![Tensor::zeros(&[1, HEADS, 64, HEAD_DIM]); 2 * LAYERS];
        let mut guesses = Tensor::zeros(&[1, GUESSES]);
        let mut last = self.tokens.start as i64;
        let mut ids = Vec::new();
        while ids.len() + GUESSES < MAX_TOKENS && !is_loop(&ids) {
            if ids.len() + GUESSES + 1 > past[0].shape[2] {
                past = past.iter().map(grow).collect();
            }
            let cursor = Tensor::new(&[1, 1], vec![ids.len() as i64]);
            let current = Tensor::new(&[1, 1], vec![last]);
            let mut feed = vec![
                ("cursor", Input::I64(&cursor)),
                ("current_token", Input::I64(&current)),
                ("proposals", Input::I64(&guesses)),
            ];
            feed.extend(self.cross.iter().map(String::as_str).zip(cross.iter().map(Input::F32)));
            feed.extend(self.past.iter().map(String::as_str).zip(past.iter().map(Input::F32)));
            let mut out = self.decoder.run(&feed)?;
            // what follows the last token, and what follows each guess
            let next = out.i64(2 * LAYERS).data;
            let right = guesses.data.iter().zip(&next).take_while(|(guess, next)| guess == next).count();
            for &id in &next[..=right] {
                if id as usize == self.tokens.end {
                    return Ok(Some(ids));
                }
                ids.push(id as usize);
                last = id;
            }
            guesses = out.i64(2 * LAYERS + 1);
            past = (0..2 * LAYERS).map(|i| out.f32(i)).collect();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{LOOPS, is_loop};

    #[test]
    fn a_reading_that_repeats_itself_is_a_loop() {
        let zeros: Vec<usize> = [5, 7].into_iter().cycle().take(LOOPS).collect();
        assert!(is_loop(&[&[1, 2, 3], &zeros[..]].concat()));
        assert!(!is_loop(&zeros[1..]));
        assert!(!is_loop(&(0..2 * LOOPS).collect::<Vec<_>>()));
    }
}
