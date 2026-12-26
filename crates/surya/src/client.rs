//! Questions to the server, many at a time.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use imgops::{Rgb, resize_lanczos};
use pyext::{pysum, round0, rstrip};
use serde_json::{Value, json};

use crate::{LOGGER, ends_in_loop, http, prompts};

const TOP_P: f64 = 0.1;
const RETRIES: u32 = 3;

/// The three questions the model knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prompt {
    Layout,
    Block,
    FullPage,
}

impl Prompt {
    pub fn text(self) -> &'static str {
        match self {
            Prompt::Layout => prompts::LAYOUT,
            Prompt::Block => prompts::BLOCK,
            Prompt::FullPage => prompts::FULL_PAGE,
        }
    }
}

/// A question about an image.
#[derive(Clone)]
pub struct Request<'a> {
    pub image: Cow<'a, Rgb>,
    pub prompt: Prompt,
    pub max_tokens: usize,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    /// Asks the server to hold the answer to the layout's JSON schema.
    pub is_guided: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub text: String,
    pub error: bool,
    /// The mean probability of the tokens.
    pub probability: Option<f64>,
    /// Why the model stopped: `stop`, or `length` at the limit of tokens.
    pub finish: Option<String>,
}

/// The image in a size the model takes: sides that are multiples of 28 and
/// neither too few pixels nor too many.
pub fn scale_to_fit(image: &Rgb) -> Cow<'_, Rgb> {
    const GRID: i64 = 28;
    const MOST: i64 = 3072 * 2048;
    const LEAST: i64 = 1792 * 28;
    if image.data.is_empty() {
        return Cow::Borrowed(image);
    }
    let (w, h) = (image.w as f64, image.h as f64);
    let pixels = (image.w * image.h) as i64;
    let scale = match pixels {
        p if p > MOST => (MOST as f64 / p as f64).powf(0.5),
        p if p < LEAST => (LEAST as f64 / p as f64).powf(0.5),
        _ => 1.0,
    };
    let blocks = |side: f64| (round0(side * scale / GRID as f64) as i64).max(1);
    let (mut across, mut down) = (blocks(w), blocks(h));
    while across * down * GRID * GRID > MOST && (across, down) != (1, 1) {
        let loss = |across: i64, down: i64| (across as f64 / down as f64 - w / h).abs();
        if down == 1 || across > 1 && loss(across - 1, down) < loss(across, down - 1) {
            across -= 1;
        } else {
            down -= 1;
        }
    }
    let size = ((across * GRID) as usize, (down * GRID) as usize);
    if size == (image.w, image.h) { Cow::Borrowed(image) } else { Cow::Owned(resize_lanczos(image, size.0, size.1)) }
}

/// The image as a PNG file.
pub fn encode_png(image: &Rgb) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.w as u32, image.h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Fast);
    let written = encoder.write_header().and_then(|mut w| w.write_image_data(image.data.as_flattened()));
    written.expect("writing to memory does not fail");
    out
}

pub fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `llama-server --special` returns the token that ends an answer as well.
pub const END_MARKERS: [&str; 3] = ["<|im_end!>", "<|im_end|>", "<|endoftext|>"];

pub fn strip_end_marker(text: &str) -> &str {
    let stripped = rstrip(text);
    END_MARKERS.iter().find_map(|m| stripped.strip_suffix(m)).map_or(text, rstrip)
}

/// How to ask one server.
pub struct Client {
    pub agent: ureq::Agent,
    /// Up to and including `/v1`.
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    /// Requests at a time.
    pub parallel: usize,
    pub logprobs: bool,
    pub stop: Vec<String>,
    pub stop_token_ids: Vec<i64>,
    pub allows_schema: bool,
}

/// The parts of a completion that matter.
fn read_answer(completion: &Value) -> Option<Answer> {
    let choice = completion.get("choices")?.get(0)?;
    let text = choice.get("message")?.get("content").and_then(Value::as_str).unwrap_or("");
    let tokens = choice.pointer("/logprobs/content").and_then(Value::as_array);
    let chances: Vec<f64> =
        tokens.into_iter().flatten().filter_map(|t| t.get("logprob")?.as_f64()).map(f64::exp).collect();
    Some(Answer {
        text: strip_end_marker(text).to_owned(),
        error: false,
        probability: (!chances.is_empty()).then(|| pysum(chances.iter().copied()) / chances.len() as f64),
        finish: choice.get("finish_reason").and_then(Value::as_str).map(str::to_owned),
    })
}

impl Client {
    fn body(&self, request: &Request, image: &str, temperature: f64, top_p: f64) -> Value {
        let mut body = json!({
            "messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{image}")}},
                {"type": "text", "text": request.prompt.text()},
            ]}],
            "model": self.model,
            "max_tokens": request.max_tokens,
            "temperature": request.temperature.unwrap_or(temperature),
            "top_p": request.top_p.unwrap_or(top_p),
        });
        if self.logprobs {
            body["logprobs"] = true.into();
        }
        if !self.stop.is_empty() {
            body["stop"] = json!(self.stop);
        }
        if !self.stop_token_ids.is_empty() {
            body["stop_token_ids"] = json!(self.stop_token_ids);
        }
        if request.is_guided && self.allows_schema {
            let schema = json!({"name": "structured_output", "schema": prompts::layout_schema(), "strict": true});
            body["response_format"] = json!({"type": "json_schema", "json_schema": schema});
        }
        body
    }

    fn ask_once(&self, request: &Request, image: &str, temperature: f64, top_p: f64) -> Answer {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let key = format!("Bearer {}", self.api_key);
        let body = self.body(request, image, temperature, top_p);
        let answer = http::post_again(&self.agent, &url, &[("Authorization", &key)], &body, 2);
        let answer = answer.map_err(|e| e.to_string());
        let read = answer.and_then(|a| read_answer(&a).ok_or_else(|| "a completion without choices".to_owned()));
        read.unwrap_or_else(|e| {
            LOGGER.warning(&format!("Inference error: {e}"));
            Answer { error: true, ..Answer::default() }
        })
    }

    /// Asks again after errors and answers that end in a loop, more freely
    /// each time.
    fn ask(&self, request: &Request) -> Answer {
        let image = base64(&encode_png(&scale_to_fit(&request.image)));
        let mut answer = self.ask_once(request, &image, 0.0, TOP_P);
        for retry in 1..=RETRIES {
            let text: Vec<char> = answer.text.chars().collect();
            let is_loop = ends_in_loop(&text) || text.len() > 50 && ends_in_loop(&text[..text.len() - 50]);
            if !answer.error && !is_loop {
                break;
            }
            if answer.error {
                std::thread::sleep(Duration::from_secs_f64(1.5 * f64::from(retry)));
            }
            let top_p = if answer.error { TOP_P } else { 0.95 };
            answer = self.ask_once(request, &image, (0.2 * f64::from(retry)).min(0.8), top_p);
        }
        answer
    }

    /// The answers in the order of the questions.
    pub fn ask_all(&self, requests: &[Request]) -> Vec<Answer> {
        let next = AtomicUsize::new(0);
        let answers: Vec<Mutex<Answer>> = requests.iter().map(|_| Mutex::default()).collect();
        std::thread::scope(|scope| {
            for _ in 0..self.parallel.min(requests.len()) {
                scope.spawn(|| {
                    while let Some((i, request)) =
                        Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, requests.get(i)?)))
                    {
                        *answers[i].lock().expect("no thread panicked") = self.ask(request);
                    }
                });
            }
        });
        answers.into_iter().map(|a| a.into_inner().expect("no thread panicked")).collect()
    }
}
