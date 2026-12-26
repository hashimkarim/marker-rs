use std::time::Duration;

use pyext::env;
use serde_json::{Value, json};
use surya::http::{HttpError, agent, post};
use ureq::Agent;

use super::google_auth::Credentials;
use super::{Answer, BaseService, Question, Service, Usage, required, webp};
use crate::config::Config;
use crate::{Result, log, settings};

settings! {
    BaseGeminiService {
        gemini_model_name: String = "gemini-3.5-flash".into(),
        /// The tokens the model may think with.
        thinking_budget: Option<i64> = None,
    }
}

settings! {
    GoogleGeminiService {
        gemini_api_key: Option<String> = None,
    }
}

settings! {
    GoogleVertexService {
        vertex_project_id: Option<String> = None,
        vertex_location: Option<String> = Some("us-central1".into()),
        gemini_model_name: Option<String> = Some("gemini-3.5-flash".into()),
        /// Whether to use reserved capacity.
        vertex_dedicated: bool = false,
    }
}

enum Access {
    Key(String),
    Google(Credentials),
}

/// Google's models, with an API key or on Vertex AI.
pub struct Gemini {
    base: BaseService,
    agent: Agent,
    url: String,
    access: Access,
    is_dedicated: bool,
    thinking_budget: Option<i64>,
}

fn host(variable: &str, default: String) -> String {
    env::var(variable).unwrap_or(default).trim_end_matches('/').to_owned()
}

impl Gemini {
    pub fn with_key(base: BaseService, config: &Config) -> Result<Self> {
        const CLASS: &str = "GoogleGeminiService";
        let model = BaseGeminiService::named(CLASS, config)?;
        let [key] = required(CLASS, [("gemini_api_key", GoogleGeminiService::new(config)?.gemini_api_key)])?;
        let host = host("GOOGLE_GEMINI_BASE_URL", "https://generativelanguage.googleapis.com".into());
        let name = &model.gemini_model_name;
        let kind = if name.starts_with("models/") || name.starts_with("tunedModels/") { "" } else { "models/" };
        Ok(Gemini {
            agent: agent(base.timeout()),
            base,
            url: format!("{host}/v1beta/{kind}{name}:generateContent"),
            access: Access::Key(key.trim().to_owned()),
            is_dedicated: false,
            thinking_budget: model.thinking_budget,
        })
    }

    pub fn on_vertex(base: BaseService, config: &Config) -> Result<Self> {
        const CLASS: &str = "GoogleVertexService";
        let own = GoogleVertexService::new(config)?;
        let values = [
            ("vertex_project_id", own.vertex_project_id),
            ("vertex_location", own.vertex_location),
            ("gemini_model_name", own.gemini_model_name),
        ];
        let [project, location, model] = required(CLASS, values)?;
        let host = host(
            "GOOGLE_VERTEX_BASE_URL",
            match location.as_str() {
                "global" => "https://aiplatform.googleapis.com".into(),
                "us" | "eu" => format!("https://aiplatform.{location}.rep.googleapis.com"),
                _ => format!("https://{location}-aiplatform.googleapis.com"),
            },
        );
        let is_path = ["projects/", "models/", "publishers/"].iter().any(|p| model.starts_with(p));
        let model = match model.split_once('/') {
            Some(_) if is_path => model,
            Some((publisher, model)) => format!("publishers/{publisher}/models/{model}"),
            None => format!("publishers/google/models/{model}"),
        };
        let folder = match model.starts_with("projects/") {
            true => String::new(),
            false => format!("projects/{project}/locations/{location}/"),
        };
        let agent = agent(base.timeout());
        Ok(Gemini {
            access: Access::Google(Credentials::new(agent.clone())),
            agent,
            base,
            url: format!("{host}/v1beta1/{folder}{model}:generateContent"),
            is_dedicated: own.vertex_dedicated,
            thinking_budget: BaseGeminiService::named(CLASS, config)?.thinking_budget,
        })
    }

    fn send(&self, body: &Value) -> std::result::Result<Value, HttpError> {
        let timeout = self.base.timeout.to_string();
        let mut headers = vec![("X-Server-Timeout", timeout.as_str())];
        let bearer;
        match &self.access {
            Access::Key(key) => headers.push(("x-goog-api-key", key)),
            Access::Google(credentials) => {
                bearer = format!("Bearer {}", credentials.token()?);
                headers.push(("Authorization", &bearer));
                headers.extend(credentials.quota_project().map(|project| ("x-goog-user-project", project)));
            }
        }
        if self.is_dedicated {
            headers.push(("x-vertex-ai-llm-request-type", "dedicated"));
        }
        post(&self.agent, &self.url, &headers, body)
    }
}

/// How many seconds the service asks to wait.
fn retry_delay(error: &HttpError) -> Option<f64> {
    let reply: Value = serde_json::from_str(&error.message).ok()?;
    let details = [&reply["error"]["details"], &reply["details"]];
    let details = details.into_iter().find(|d| d.as_array().is_some_and(|a| !a.is_empty()))?.as_array()?;
    let infos = details.iter().filter(|d| d["@type"].as_str().is_some_and(|t| t.ends_with("RetryInfo")));
    infos.filter_map(|d| d["retryDelay"].as_str()?.strip_suffix('s')?.parse().ok()).next().filter(|s| *s != 0.0)
}

impl Service for Gemini {
    fn ask(&self, question: &Question) -> Result<Answer> {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE;
        let mut parts = Vec::new();
        for image in &question.images {
            let data = json!({"data": URL_SAFE.encode(webp(image)?), "mime_type": "image/webp"});
            parts.push(json!({"inlineData": data}));
        }
        parts.push(json!({"text": question.prompt}));
        let mut settings = json!({"temperature": 0.0});
        if let Some(most) = self.base.max_output_tokens.filter(|m| *m > 0) {
            settings["maxOutputTokens"] = most.into();
        }
        settings["responseMimeType"] = "application/json".into();
        settings["responseSchema"] = question.schema.of_service("gemini").clone();
        if let Some(budget) = self.thinking_budget {
            settings["thinkingConfig"] = json!({"thinking_budget": budget});
        }
        let mut body = json!({"contents": [{"parts": parts, "role": "user"}], "generationConfig": settings});

        let tries = self.base.max_retries + 1;
        let mut usage = Usage::default();
        for attempt in 1..=tries {
            let is_last = attempt == tries;
            let given_up = format!("Max retries reached. Giving up. (Attempt {attempt}/{tries})");
            match self.send(&body) {
                Ok(reply) => {
                    let text = &reply["candidates"][0]["content"]["parts"][0]["text"];
                    let count = reply["usageMetadata"]["totalTokenCount"].as_i64();
                    let (Some(text), Some(count)) = (text.as_str(), count) else {
                        log::error(&format!("Exception: an answer without text or token count: {reply}"));
                        break;
                    };
                    usage = Usage { requests: usage.requests + 1, tokens: usage.tokens + count };
                    let (answer, error) = Answer::read(text, count);
                    let Some(e) = error else { return Ok(Answer { usage, ..answer }) };
                    // Another temperature may give another answer.
                    body["generationConfig"]["temperature"] = 0.2.into();
                    if is_last {
                        log::error(&format!("JSONDecodeError: {e}. {given_up}"));
                    } else {
                        log::warning(&format!("JSONDecodeError: {e}. Retrying... (Attempt {attempt}/{tries})"));
                    }
                }
                Err(e) if matches!(e.status, Some(429 | 443 | 503)) => {
                    if is_last {
                        log::error(&format!("APIError: {e}. {given_up}"));
                        break;
                    }
                    let wait = retry_delay(&e).unwrap_or((attempt * self.base.retry_wait_time) as f64);
                    log::warning(&format!("APIError: {e}. Retrying in {wait} seconds... (Attempt {attempt}/{tries})"));
                    std::thread::sleep(Duration::try_from_secs_f64(wait).unwrap_or_default());
                }
                Err(e) => {
                    log::error(&format!("APIError: {e}"));
                    break;
                }
            }
        }
        Ok(Answer { usage, ..Answer::none() })
    }
}
