//! Beam search with a token n-gram language model, for lines the recognizer is
//! unsure of.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pyext::{exp_f32, log_f32, pairwise_sum_f32};
use serde_json::Value;

use crate::Result;

const BEAM: usize = 8;
const TOP: usize = 8;
const BLANK_SKIP: f64 = 0.999;
/// A class under this probability is not tried at a step.
const FLOOR: f64 = 3e-3;

/// Sorted keys and their values, for one history length.
struct Table {
    keys: Vec<u64>,
    values: Vec<f32>,
}

impl Table {
    fn get(&self, key: u64) -> Option<f64> {
        self.keys.binary_search(&key).ok().map(|i| self.values[i] as f64)
    }

    fn max(&self) -> f64 {
        self.values.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v)) as f64
    }
}

/// A backoff model: per history length, the log-probabilities of (history,
/// token) pairs and the backoff weights of histories, as packed keys.
struct Ngrams {
    order: usize,
    bits: u32,
    log_vocab: f64,
    pairs: Vec<Table>,
    backoffs: Vec<Table>,
    /// no log-probability is higher
    max: f64,
}

impl Ngrams {
    fn load(path: &Path) -> Result<Ngrams> {
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?))?;
        let mut array = |name: String| -> Result<Vec<u8>> {
            let mut bytes = Vec::new();
            zip.by_name(&format!("{name}.npy"))?.read_to_end(&mut bytes)?;
            // magic (6), version (2), header length (2, or 4 from version 2 on)
            let start = match bytes.get(6) {
                Some(1) => 10 + u16::from_le_bytes([bytes[8], bytes[9]]) as usize,
                Some(_) => 12 + u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize,
                None => return Err("not a numpy array".into()),
            };
            Ok(bytes.split_off(start))
        };
        let wide =
            |bytes: Vec<u8>| -> Vec<u64> { bytes.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b)).collect() };
        let order = wide(array("order".into())?)[0] as usize;
        let vocab = wide(array("vocab_size".into())?)[0] as f64;
        let bits = array("bits".into()).map_or(11, |b| wide(b)[0] as u32);
        let mut table = |key: &str, value: &str, n: usize| -> Result<Table> {
            let keys = wide(array(format!("{key}{n}"))?);
            let values = array(format!("{value}{n}"))?.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            Ok(Table { keys, values })
        };
        let pairs = (0..order).map(|n| table("k", "v", n)).collect::<Result<Vec<_>>>()?;
        let backoffs = (0..order).map(|n| table("hk", "hb", n)).collect::<Result<Vec<_>>>()?;
        let top = pairs.iter().map(Table::max).fold(f64::NEG_INFINITY, f64::max).max(-vocab.ln());
        let raise: f64 = backoffs.iter().filter(|t| !t.keys.is_empty()).map(|t| t.max().max(0.0)).sum();
        Ok(Ngrams { order, bits, log_vocab: vocab.ln(), pairs, backoffs, max: top + raise })
    }

    /// The log-probability of the token in a key's low bits after the history
    /// above them.
    fn logp(&self, key: u64) -> f64 {
        let token = key & ((1 << self.bits) - 1);
        let history = key >> self.bits;
        let part = |n: usize| history & ((1u64 << (self.bits * n as u32)) - 1);
        // backoff weights up to the longest history the model has seen
        let mut weights = vec![self.backoffs[0].get(0).unwrap_or(0.0)];
        weights.extend((1..self.order).map_while(|n| self.backoffs[n].get(part(n))));
        let mut sum = 0.0;
        for (n, weight) in weights.iter().enumerate().rev() {
            if let Some(p) = self.pairs[n].get(part(n) << self.bits | token) {
                return sum + p;
            }
            sum += weight;
        }
        sum - self.log_vocab
    }
}

/// A recognizer's language model, read from its file when first needed.
pub struct LanguageModel {
    path: PathBuf,
    ngrams: OnceLock<std::result::Result<Ngrams, String>>,
    alpha: f64,
    beta: f64,
    /// lines under this confidence are searched
    pub gate: f64,
}

/// One step's likely classes, best first, and the blank's log-probability.
struct Step {
    blank: f64,
    classes: Vec<(u32, f64)>,
}

fn step(logits: &[f32]) -> Step {
    let max = logits.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v));
    let shifted: Vec<f32> = logits.iter().map(|v| v - max).collect();
    let exp: Vec<f32> = shifted.iter().map(|&v| exp_f32(v)).collect();
    let log_sum = log_f32(pairwise_sum_f32(&exp));
    let floor = FLOOR.ln();
    let mut classes: Vec<(u32, f32)> =
        shifted.iter().enumerate().map(|(c, v)| (c as u32, v - log_sum)).filter(|c| c.1 as f64 >= floor).collect();
    classes.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    classes.truncate(TOP);
    let classes = classes.into_iter().filter(|c| c.0 != 0).map(|(c, v)| (c, v as f64)).collect();
    Step { blank: (shifted[0] - log_sum) as f64, classes }
}

fn log_add(a: f64, b: f64) -> f64 {
    if a == f64::NEG_INFINITY {
        return b;
    }
    if b == f64::NEG_INFINITY {
        return a;
    }
    let m = if a > b { a } else { b };
    m + ((a - m).exp() + (b - m).exp()).ln()
}

#[derive(Clone, Copy)]
struct Beam {
    /// node of the token trie
    node: usize,
    blank: f64,
    other: f64,
    lm: f64,
    /// the last token's place in the list of steps
    steps: Option<usize>,
    history: u64,
    total: f64,
}

impl LanguageModel {
    pub fn new(path: PathBuf, params: &Value) -> LanguageModel {
        let number = |key: &str, default: f64| params[key].as_f64().unwrap_or(default);
        LanguageModel {
            path,
            ngrams: OnceLock::new(),
            alpha: number("alpha", 0.5),
            beta: number("beta", 1.5),
            gate: number("gate", 0.9),
        }
    }

    /// CTC prefix beam search over a line's logits, `classes` to a step: the
    /// tokens and the step of each.
    pub fn search(&self, logits: &[f32], classes: usize) -> Result<Vec<(usize, usize)>> {
        const NONE: f64 = f64::NEG_INFINITY;
        let model = self
            .ngrams
            .get_or_init(|| Ngrams::load(&self.path).map_err(|e| format!("{}: {e}", self.path.display())))
            .as_ref()
            .map_err(String::as_str)?;
        let mask = (1u64 << (model.bits * (model.order as u32 - 1))) - 1;
        let skip = BLANK_SKIP.ln();
        let reach = self.beta + self.alpha * model.max;
        // a prefix is a node: its parent and its last token
        let mut nodes: Vec<(usize, u32)> = vec![(0, 0)];
        let mut trie: HashMap<(usize, u32), usize> = HashMap::new();
        let mut steps: Vec<(usize, Option<usize>)> = Vec::new();
        let mut known: HashMap<u64, f64> = HashMap::new();
        let mut beams = vec![Beam { node: 0, blank: 0.0, other: NONE, lm: 0.0, steps: None, history: 0, total: 0.0 }];
        for (t, row) in logits.chunks_exact(classes).enumerate() {
            let Step { blank, classes } = step(row);
            if blank > skip {
                for b in &mut beams {
                    let total = b.total + blank;
                    (b.blank, b.other, b.total) = (total, NONE, total);
                }
                continue;
            }
            // each beam as it stands: a blank, or its last token again
            let mut next: Vec<Beam> = beams
                .iter()
                .map(|b| {
                    let last = nodes[b.node].1;
                    let again = classes.iter().find(|c| c.0 == last).map_or(NONE, |c| b.other + c.1);
                    Beam { blank: b.total + blank, other: again, ..*b }
                })
                .collect();
            // what cannot reach the lowest of a full set needs no score
            let mut floor = NONE;
            if beams.len() >= BEAM {
                for b in &next {
                    let score = log_add(b.blank, b.other) + b.lm;
                    if score < floor || floor == NONE {
                        floor = score;
                    }
                }
            }
            floor -= 1e-9;
            let mut longer: Vec<(Beam, u32, f64)> = Vec::new();
            for b in &beams {
                let last = nodes[b.node].1;
                for &(c, p) in &classes {
                    let from = if c == last { b.blank + p } else { b.total + p };
                    if from == NONE {
                        continue;
                    }
                    let node = trie.get(&(b.node, c));
                    if let Some(old) = node.and_then(|n| next.iter_mut().find(|b| b.node == *n)) {
                        old.other = log_add(old.other, from);
                    } else if from + b.lm + reach >= floor {
                        longer.push((*b, c, from));
                    }
                }
            }
            for (b, c, from) in longer {
                let node = *trie.entry((b.node, c)).or_insert_with(|| {
                    nodes.push((b.node, c));
                    nodes.len() - 1
                });
                let key = b.history << model.bits | (c as u64 + 1);
                let logp = *known.entry(key).or_insert_with(|| model.logp(key));
                steps.push((t, b.steps));
                next.push(Beam {
                    node,
                    blank: NONE,
                    other: from,
                    lm: b.lm + self.alpha * logp + self.beta,
                    steps: Some(steps.len() - 1),
                    history: key & mask,
                    total: 0.0,
                });
            }
            next.iter_mut().for_each(|b| b.total = log_add(b.blank, b.other));
            next.sort_by(|a, b| (b.total + b.lm).total_cmp(&(a.total + a.lm)));
            next.truncate(BEAM);
            beams = next;
        }
        let best = beams.into_iter().reduce(|a, b| if b.total + b.lm > a.total + a.lm { b } else { a }).unwrap();
        let mut out = Vec::new();
        let (mut node, mut at) = (best.node, best.steps);
        while node > 0 {
            let (t, earlier) = steps[at.unwrap()];
            out.push((nodes[node].1 as usize, t));
            (node, at) = (nodes[node].0, earlier);
        }
        out.reverse();
        Ok(out)
    }
}
