//! Language models behind web services, which correct what was read.

mod claude;
mod gemini;
mod google_auth;
mod ollama;
mod openai;
mod schema;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use imgops::Rgb;
use serde_json::{Value, json};

use crate::config::Config;
use crate::{Result, settings};

pub use schema::Schema;

/// Something to ask a language model.
pub struct Question {
    pub prompt: String,
    pub images: Vec<Rgb>,
    /// The form of the answer.
    pub schema: Schema,
}

pub struct Answer {
    /// The answer as JSON; `{}` if there is none.
    pub value: Value,
    pub usage: Usage,
}

/// What a question cost.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Usage {
    /// The requests that the service answered.
    pub requests: i64,
    pub tokens: i64,
}

impl Usage {
    fn once(tokens: i64) -> Self {
        Usage { requests: 1, tokens }
    }
}

impl Answer {
    fn none() -> Self {
        Answer { value: json!({}), usage: Usage::default() }
    }

    /// The JSON a model wrote.
    fn read(text: &str, tokens: i64) -> (Self, Option<serde_json::Error>) {
        let (value, error) = match serde_json::from_str(text) {
            Ok(value) => (value, None),
            Err(e) => (json!({}), Some(e)),
        };
        (Answer { value, usage: Usage::once(tokens) }, error)
    }
}

pub trait Service: Sync {
    /// Asks and waits for the answer. A service that fails gives an empty
    /// answer; an error means that the question cannot be asked.
    fn ask(&self, question: &Question) -> Result<Answer>;
}

settings! {
    /// The settings that all services share.
    BaseService {
        /// Seconds.
        timeout: usize = 30,
        max_retries: usize = 2,
        /// Seconds; the wait grows with each try.
        retry_wait_time: usize = 3,
        max_output_tokens: Option<usize> = None,
    }
}

impl BaseService {
    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout as u64)
    }

    /// Repeats a request while the service is overloaded or too slow.
    fn insist(&self, name: &str, mut ask: impl FnMut() -> std::result::Result<Answer, Failure>) -> Answer {
        let tries = self.max_retries + 1;
        for attempt in 1..=tries {
            match ask() {
                Ok(answer) => return answer,
                Err(Failure { message, is_overload: false }) => {
                    crate::log::error(&format!("{name} inference failed: {message}"));
                    break;
                }
                Err(Failure { message, .. }) if attempt == tries => crate::log::error(&format!(
                    "Rate limit error: {message}. Max retries reached. Giving up. (Attempt {attempt}/{tries})"
                )),
                Err(Failure { message, .. }) => {
                    let wait = attempt * self.retry_wait_time;
                    crate::log::warning(&format!(
                        "Rate limit error: {message}. Retrying in {wait} seconds... (Attempt {attempt}/{tries})"
                    ));
                    std::thread::sleep(Duration::from_secs(wait as u64));
                }
            }
        }
        Answer::none()
    }
}

/// Why a request to a service gave nothing.
struct Failure {
    message: String,
    /// It may work later: too many requests, or no answer in time.
    is_overload: bool,
}

impl From<surya::http::HttpError> for Failure {
    fn from(e: surya::http::HttpError) -> Self {
        Failure { message: e.to_string(), is_overload: e.timed_out || e.status == Some(429) }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure { message, is_overload: false }
    }
}

fn webp(image: &Rgb) -> Result<Vec<u8>> {
    imgops::encode_webp(image).ok_or_else(|| "cannot write empty image as WEBP".into())
}

fn webp_base64(image: &Rgb) -> Result<String> {
    Ok(BASE64.encode(webp(image)?))
}

/// The values of settings that a service cannot do without.
fn required<const N: usize>(class: &str, values: [(&str, Option<String>); N]) -> Result<[String; N]> {
    let missing: String = values.iter().filter(|v| v.1.is_none()).map(|v| format!("{}, ", v.0)).collect();
    if !missing.is_empty() {
        return Err(format!("In order to use {class}, you must set the configuration values `{missing}`.").into());
    }
    Ok(values.map(|v| v.1.unwrap()))
}

/// The service with the name of its Python class, or its import path.
pub fn open(name: &str, config: &Config) -> Result<Box<dyn Service>> {
    let class = name.rsplit('.').next().unwrap_or(name);
    let base = BaseService::named(class, config)?;
    Ok(match class {
        "GoogleGeminiService" => Box::new(gemini::Gemini::with_key(base, config)?),
        "GoogleVertexService" => Box::new(gemini::Gemini::on_vertex(base, config)?),
        "ClaudeService" => Box::new(claude::Claude::new(base, config)?),
        "OpenAIService" => Box::new(openai::OpenAi::new(base, config)?),
        "AzureOpenAIService" => Box::new(openai::OpenAi::on_azure(base, config)?),
        "OpenRouterService" => Box::new(openai::OpenAi::on_openrouter(base, config)?),
        "OllamaService" => Box::new(ollama::Ollama::new(base, config)?),
        _ => return Err(format!("unknown LLM service {name}").into()),
    })
}
