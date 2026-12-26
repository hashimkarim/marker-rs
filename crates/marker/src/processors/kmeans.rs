//! `sklearn.cluster.KMeans(n_clusters=k, random_state=0)` for numbers.
//!
//! Which cluster a number falls in depends on the random start, so this
//! follows scikit-learn 1.10 and numpy's generator step by step.

use pyext::{mean, pairwise_sum};

const CHUNK: usize = 256;
const MAX_STEPS: usize = 300;
const TOLERANCE: f64 = 1e-4;

/// The Mersenne Twister as numpy's `RandomState` uses it.
struct Mt19937 {
    key: [u32; 624],
    at: usize,
}

impl Mt19937 {
    fn new(seed: u32) -> Self {
        let mut key = [seed; 624];
        for i in 1..key.len() {
            key[i] = 1_812_433_253u32.wrapping_mul(key[i - 1] ^ key[i - 1] >> 30).wrapping_add(i as u32);
        }
        Mt19937 { key, at: 624 }
    }

    fn next(&mut self) -> u32 {
        if self.at == 624 {
            for i in 0..624 {
                let y = self.key[i] & 0x8000_0000 | self.key[(i + 1) % 624] & 0x7fff_ffff;
                self.key[i] = self.key[(i + 397) % 624] ^ (y >> 1) ^ ((y & 1) * 0x9908_b0df);
            }
            self.at = 0;
        }
        let mut y = self.key[self.at];
        self.at += 1;
        y ^= y >> 11;
        y ^= y << 7 & 0x9d2c_5680;
        y ^= y << 15 & 0xefc6_0000;
        y ^ y >> 18
    }

    /// A number from 0 up to 1.
    fn uniform(&mut self) -> f64 {
        let (a, b) = ((self.next() >> 5) as f64, (self.next() >> 6) as f64);
        (a * 67_108_864.0 + b) / 9_007_199_254_740_992.0
    }
}

/// Distances of all numbers to the nearest centre, and their sum per chunk.
#[derive(Clone)]
struct Trial {
    distances: Vec<f64>,
    chunks: Vec<f64>,
}

fn trial(x: &[f64], candidate: usize, closest: &[f64]) -> Trial {
    let c = x[candidate];
    let distances: Vec<f64> = x
        .iter()
        .zip(closest)
        .map(|(&x, &closest)| {
            let norms = x * x + c * c;
            let mut distance = -2.0 * (c * x) + norms;
            if distance < 1e-8 * norms {
                distance = (x - c) * (x - c);
            }
            if closest < distance { closest } else { distance }
        })
        .collect();
    let chunks = distances.chunks(CHUNK).map(|c| c.iter().fold(0.0, |a, d| a + d)).collect();
    Trial { distances, chunks }
}

/// A number, by its share of the distances.
fn sample(trial: &Trial, uniform: f64) -> usize {
    let sums: Vec<f64> = trial
        .chunks
        .iter()
        .scan(0.0, |sum, c| {
            *sum += c;
            Some(*sum)
        })
        .collect();
    let mut left = uniform * sums[sums.len() - 1];
    let chunk = sums[..sums.len() - 1].partition_point(|s| *s < left);
    if chunk > 0 {
        left -= sums[chunk - 1];
    }
    let start = chunk * CHUNK;
    let mut picked = start;
    let mut sum = 0.0;
    for (i, &d) in trial.distances.iter().enumerate().skip(start).take(CHUNK) {
        if d > 0.0 {
            picked = i;
            sum += d;
            if sum >= left {
                break;
            }
        }
    }
    picked
}

fn start_centers(x: &[f64], count: usize) -> Vec<f64> {
    let mut random = Mt19937::new(0);
    let trials = 2 + (count as f64).ln() as usize;
    let share = 1.0 / x.len() as f64;
    let mut cumulative: Vec<f64> = Vec::with_capacity(x.len());
    for _ in x {
        cumulative.push(cumulative.last().map_or(share, |c| c + share));
    }
    let total = cumulative[x.len() - 1];
    let uniform = random.uniform();
    let first = cumulative.partition_point(|c| c / total <= uniform);
    let mut centers = vec![x[first]];
    let mut best = trial(x, first, &vec![f64::INFINITY; x.len()]);
    for _ in 1..count {
        let uniforms: Vec<f64> = (0..trials).map(|_| random.uniform()).collect();
        let tried = uniforms.into_iter().map(|u| {
            let candidate = sample(&best, u);
            let trial = trial(x, candidate, &best.distances);
            (pairwise_sum(&trial.chunks), candidate, trial)
        });
        let (_, candidate, trial) =
            tried.reduce(|a, b| if b.0 < a.0 { b } else { a }).expect("there are at least two trials");
        centers.push(x[candidate]);
        best = trial;
    }
    centers
}

/// The nearest centre of each number.
fn assign(x: &[f64], centers: &[f64]) -> Vec<usize> {
    let nearest = |x: &f64| {
        let distance = |c: &f64| -2.0 * (x * c) + c * c;
        let distances: Vec<f64> = centers.iter().map(distance).collect();
        (1..centers.len()).fold(0, |a, i| if distances[i] < distances[a] { i } else { a })
    };
    x.iter().map(nearest).collect()
}

/// The centres of the groups; a group without numbers takes over the number
/// furthest from its centre.
fn update(x: &[f64], labels: &[usize], old: &[f64]) -> Vec<f64> {
    let mut sums = vec![0.0; old.len()];
    let mut counts = vec![0.0; old.len()];
    // As with one thread. With more, Python adds up partial sums of 256 numbers
    // in the order the threads finish, so the last bit is up to chance.
    for (x, &label) in x.iter().zip(labels) {
        sums[label] += x;
        counts[label] += 1.0;
    }
    let empty: Vec<usize> = (0..old.len()).filter(|&i| counts[i] == 0.0).collect();
    let distances: Vec<f64> = x.iter().zip(labels).map(|(x, &l)| (x - old[l]) * (x - old[l])).collect();
    if !empty.is_empty() && distances.iter().any(|d| *d > 0.0) {
        let mut furthest: Vec<usize> = (0..x.len()).collect();
        furthest.sort_by(|a, b| distances[*b].total_cmp(&distances[*a]).then(b.cmp(a)));
        for (new, far) in empty.into_iter().zip(furthest) {
            sums[labels[far]] -= x[far];
            counts[labels[far]] -= 1.0;
            sums[new] = x[far];
            counts[new] = 1.0;
        }
    }
    let largest = (1..old.len()).fold(0, |a, i| if counts[i] > counts[a] { i } else { a });
    let mut out = sums;
    for i in 0..out.len() {
        out[i] = if counts[i] > 0.0 { out[i] * (1.0 / counts[i]) } else { out[largest] };
    }
    out
}

/// The group of each number.
pub fn kmeans(values: &[f64], count: usize) -> Vec<usize> {
    let average = mean(values);
    let x: Vec<f64> = values.iter().map(|v| v - average).collect();
    let tolerance = TOLERANCE * mean(&x.iter().map(|x| x * x).collect::<Vec<_>>());
    let mut centers = start_centers(&x, count);
    let mut previous: Vec<usize> = Vec::new();
    for _ in 0..MAX_STEPS {
        let labels = assign(&x, &centers);
        let new = update(&x, &labels, &centers);
        let shifts: Vec<f64> = new.iter().zip(&centers).map(|(a, b)| (a - b) * (a - b)).collect();
        centers = new;
        if labels == previous {
            return labels;
        }
        let shift = pairwise_sum(&shifts.iter().map(|s| s.sqrt() * s.sqrt()).collect::<Vec<_>>());
        if shift <= tolerance {
            break;
        }
        previous = labels;
    }
    assign(&x, &centers)
}
