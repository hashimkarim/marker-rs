//! MathRec: a classifier finds lines that hold math, and an attention decoder
//! reads them as text with inline LaTeX.

use std::collections::HashSet;
use std::path::Path;

use imgops::Gray;
use pyext::{exp_f32, is_alpha, mean, pairwise_sum_f32};
use serde_json::Value;

use crate::lines::{Ink, crop_lines, line_batches, pad_batch, width_batches};
use crate::math_text::{AcceptHead, Reading, accept, detokenize, gate_features};
use crate::session::{Folder, Input, Outputs, Session, Tensor};
use crate::{Box5, Result};

const MATH_MIN: f32 = 0.5;
pub const MATH_MIN_CONF: f64 = 0.9;
const EARLY_STOP_MARGIN: f64 = 0.1;
const BOS: i64 = 1;
const EOS: usize = 2;
const N_SPECIAL: usize = 4;

struct GateHead {
    weights: Vec<f64>,
    bias: f64,
    min: f64,
}

pub struct MathReader {
    classifier: Session,
    encoder: Session,
    init: Session,
    step: Session,
    height: usize,
    max_tokens: usize,
    layers: usize,
    heads: usize,
    head_dim: usize,
    tokens: Vec<String>,
    chars: HashSet<char>,
    accept_head: Option<AcceptHead>,
    gate_head: Option<GateHead>,
}

pub fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

pub fn numbers(value: &Value) -> Vec<f64> {
    value.as_array().into_iter().flatten().filter_map(Value::as_f64).collect()
}

/// Greedy choice of one row of logits: the class and its probability.
fn best(logits: &[f32]) -> (usize, f64) {
    let mut at = 0;
    for (i, &v) in logits.iter().enumerate() {
        if v > logits[at] {
            at = i;
        }
    }
    let e: Vec<f32> = logits.iter().map(|&v| exp_f32(v - logits[at])).collect();
    (at, (1.0 / pairwise_sum_f32(&e)) as f64)
}

/// The keys and values of one attention, per layer.
type Cache = Vec<Tensor<f32>>;

fn take(cache: &mut Cache, rows: &[usize]) {
    for layer in cache {
        *layer = layer.take(rows);
    }
}

fn split_layers(stacked: Tensor<f32>) -> Cache {
    (0..stacked.shape[0]).map(|i| Tensor::new(&stacked.shape[1..], stacked.at(i).to_vec())).collect()
}

fn next(out: &mut Outputs, from: usize, layers: usize) -> Cache {
    (from..from + layers).map(|i| out.f32(i)).collect()
}

impl MathReader {
    pub fn load(models: &Folder) -> Result<MathReader> {
        let dir = models.dir;
        let session = |name: &str| models.session(name);
        let meta = read_json(&dir.join("math_meta.json"))?;
        let config = |key: &str| {
            meta["config"][key].as_u64().map(|v| v as usize).ok_or_else(|| format!("math_meta.json: no {key}"))
        };
        let mut tokens = vec![String::new(); N_SPECIAL];
        tokens.extend(meta["tokens"].as_array().into_iter().flatten().map(|t| t.as_str().unwrap_or("").to_owned()));
        let single = |t: &String| {
            let mut chars = t.chars();
            chars.next().filter(|_| chars.next().is_none())
        };
        let optional = |name: &str| -> Result<Option<Value>> {
            let path = dir.join(name);
            path.exists().then(|| read_json(&path)).transpose()
        };
        Ok(MathReader {
            classifier: session("mathcls.onnx")?,
            encoder: session("math_enc.onnx")?,
            init: session("math_dec_init.onnx")?,
            step: session("math_dec_step_kv.onnx")?,
            height: config("height")?,
            max_tokens: config("max_tokens")?,
            layers: config("dec_layers")?,
            heads: config("dec_heads")?,
            head_dim: config("channels")? / config("dec_heads")?,
            chars: tokens.iter().filter_map(single).collect(),
            tokens,
            accept_head: optional("math_accept.json")?.map(|h| AcceptHead {
                weights: numbers(&h["w"]),
                mean: numbers(&h["mu"]),
                scale: numbers(&h["sd"]),
                threshold: h["tau"].as_f64().unwrap_or(0.5),
            }),
            gate_head: optional("math_gate.json")?.map(|h| GateHead {
                weights: numbers(&h["w"]),
                bias: h["b"].as_f64().unwrap_or(0.0),
                min: h["z_min"].as_f64().unwrap_or(0.0),
            }),
        })
    }

    pub fn has_accept_head(&self) -> bool {
        self.accept_head.is_some()
    }

    pub fn accept(&self, reading: &Reading, in_table: bool) -> Option<String> {
        accept(reading, self.accept_head.as_ref(), MATH_MIN_CONF, in_table)
    }

    /// Whether at least 90% of the line's letters are in MathRec's vocabulary.
    pub fn writes(&self, text: &str) -> bool {
        let letters: Vec<char> = text.chars().filter(|&c| is_alpha(c)).collect();
        let known = letters.iter().filter(|c| self.chars.contains(c)).count();
        !letters.is_empty() && known as f64 >= 0.9 * letters.len() as f64
    }

    /// Of the candidate lines (crop, plain reading), those that MathRec reads:
    /// the classifier finds math and the gate expects a useful reading.
    pub fn select(&self, crops: &[&Ink], drafts: &[&str], source: &str) -> Result<Vec<usize>> {
        let mut probs = vec![0f32; crops.len()];
        let widths: Vec<usize> = crops.iter().map(|c| c.w).collect();
        for batch in line_batches(&widths) {
            let (x, w) = pad_batch(&batch.iter().map(|&j| crops[j]).collect::<Vec<_>>());
            let p = self.classifier.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&w))])?.f32(0);
            for (k, &j) in batch.iter().enumerate() {
                probs[j] = p.at(k)[0];
            }
        }
        let mut math: Vec<usize> = (0..crops.len()).filter(|&j| probs[j] > MATH_MIN).collect();
        if let Some(gate) = &self.gate_head {
            let flagged = math.len();
            let highest = math.iter().map(|&j| probs[j] as f64).fold(0.0, f64::max);
            math.retain(|&j| {
                let x = gate_features(probs[j] as f64, drafts[j], flagged, highest, crops.len(), source);
                gate.bias + gate.weights.iter().zip(x).map(|(w, v)| w * v).sum::<f64>() >= gate.min
            });
        }
        Ok(math)
    }

    /// (text with inline LaTeX, mean token probability) of each box.
    pub fn read(&self, gray: &Gray, boxes: &[Box5], threads: usize) -> Result<Vec<(String, f64)>> {
        let crops = crop_lines(gray, boxes, self.height, 1, None, threads);
        let mut out = vec![(String::new(), 0.0); crops.len()];
        let widths: Vec<usize> = crops.iter().map(|c| c.w).collect();
        for batch in width_batches(&widths, 64, 4.0, 16 * 64 * 640) {
            let lines: Vec<&Ink> = batch.iter().map(|&j| &crops[j]).collect();
            for (&j, read) in batch.iter().zip(self.decode(&lines)?) {
                if let Some(read) = read {
                    out[j] = read;
                }
            }
        }
        Ok(out)
    }

    /// Greedy decoding of one batch; `None` for a line that reads as text with
    /// LaTeX commands outside math.
    fn decode(&self, lines: &[&Ink]) -> Result<Vec<Option<(String, f64)>>> {
        let n = lines.len();
        let (x, widths) = pad_batch(lines);
        let mut encoded = self.encoder.run(&[("x", Input::F32(&x)), ("widths", Input::I64(&widths))])?;
        let memory = encoded.f32(0);
        let mut mask = encoded.f32(1);
        let mut cross = self.init.run(&[("memory", Input::F32(&memory)), ("mask", Input::F32(&mask))])?;
        let (mut cross_k, mut cross_v) = (split_layers(cross.f32(0)), split_layers(cross.f32(1)));
        let empty = || vec![Tensor::zeros(&[n, self.heads, 0, self.head_dim]); self.layers];
        let (mut self_k, mut self_v): (Cache, Cache) = (empty(), empty());
        let names: Vec<[String; 4]> = (0..self.layers)
            .map(|i| ["self_k", "self_v", "cross_k", "cross_v"].map(|name| format!("{name}{i}")))
            .collect();

        let mut token = Tensor::new(&[n], vec![BOS; n]);
        let mut read: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut probs: Vec<Vec<f64>> = vec![Vec::new(); n];
        let mut in_math = vec![false; n];
        let mut text_like = vec![false; n];
        // the lines still decoding, in batch order
        let mut rows: Vec<usize> = (0..n).collect();
        for t in 0..self.max_tokens - 1 {
            let position = Tensor::new(&[], vec![t as i64]);
            let mut feed =
                vec![("token", Input::I64(&token)), ("pos", Input::I64(&position)), ("mask", Input::F32(&mask))];
            for (i, [sk, sv, ck, cv]) in names.iter().enumerate() {
                feed.push((sk, Input::F32(&self_k[i])));
                feed.push((sv, Input::F32(&self_v[i])));
                feed.push((ck, Input::F32(&cross_k[i])));
                feed.push((cv, Input::F32(&cross_v[i])));
            }
            let mut out = self.step.run(&feed)?;
            let logits = out.f32(0);
            self_k = next(&mut out, 1, self.layers);
            self_v = next(&mut out, 1 + self.layers, self.layers);

            let chosen: Vec<(usize, f64)> = (0..rows.len()).map(|r| best(logits.at(r))).collect();
            let mut live = Vec::with_capacity(rows.len());
            for (r, &line) in rows.iter().enumerate() {
                let (id, p) = chosen[r];
                probs[line].push(p);
                if id == EOS || (probs[line].len() >= 8 && mean(&probs[line]) < MATH_MIN_CONF - EARLY_STOP_MARGIN) {
                    continue;
                }
                if id >= N_SPECIAL {
                    read[line].push(id);
                    let token = &self.tokens[id];
                    if token == "$" {
                        in_math[line] = !in_math[line];
                    } else if !in_math[line] && token.strip_prefix('\\').is_some_and(|t| t.starts_with(is_alpha)) {
                        text_like[line] = true;
                        continue;
                    }
                }
                live.push(r);
            }
            if live.is_empty() {
                break;
            }
            token = Tensor::new(&[live.len()], live.iter().map(|&r| chosen[r].0 as i64).collect());
            if live.len() < rows.len() {
                rows = live.iter().map(|&r| rows[r]).collect();
                mask = mask.take(&live);
                for cache in [&mut self_k, &mut self_v, &mut cross_k, &mut cross_v] {
                    take(cache, &live);
                }
            }
        }
        Ok((0..n)
            .map(|i| {
                (!text_like[i]).then(|| {
                    let text = detokenize(read[i].iter().map(|&id| self.tokens[id].as_str()));
                    (text, if probs[i].is_empty() { 0.0 } else { mean(&probs[i]) })
                })
            })
            .collect())
    }
}
