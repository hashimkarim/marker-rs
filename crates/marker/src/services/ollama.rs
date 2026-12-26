use serde_json::json;
use surya::http::{agent, post};
use ureq::Agent;

use super::{Answer, BaseService, Question, Service, required, webp_base64};
use crate::config::Config;
use crate::{Result, settings};

settings! {
    OllamaService {
        ollama_base_url: Option<String> = Some("http://localhost:11434".into()),
        ollama_model: Option<String> = Some("gemma3".into()),
    }
}

pub struct Ollama {
    agent: Agent,
    url: String,
    model: String,
}

impl Ollama {
    pub fn new(base: BaseService, config: &Config) -> Result<Self> {
        let own = OllamaService::new(config)?;
        let values = [("ollama_base_url", own.ollama_base_url), ("ollama_model", own.ollama_model)];
        let [url, model] = required("OllamaService", values)?;
        Ok(Ollama { agent: agent(base.timeout()), url: format!("{url}/api/generate"), model })
    }
}

impl Service for Ollama {
    fn ask(&self, question: &Question) -> Result<Answer> {
        let mut body = json!({
            "model": self.model,
            "prompt": question.prompt,
            "stream": false,
            "format": question.schema.of_service("ollama"),
        });
        if !question.images.is_empty() {
            body["images"] = question.images.iter().map(webp_base64).collect::<Result<_>>()?;
        }
        let failed = |message: String| crate::log::warning(&format!("Ollama inference failed: {message}"));
        let reply = match post(&self.agent, &self.url, &[], &body) {
            Ok(reply) if reply.is_object() => reply,
            Ok(reply) => {
                failed(format!("not an object: {reply}"));
                return Ok(Answer::none());
            }
            Err(e) => {
                failed(e.to_string());
                return Ok(Answer::none());
            }
        };
        let count = |key: &str| reply.get(key).map_or(Some(0), |v| v.as_i64());
        let Some(tokens) = count("prompt_eval_count").zip(count("eval_count")).map(|(a, b)| a + b) else {
            failed("a token count is not a number".into());
            return Ok(Answer::none());
        };
        let (answer, error) = Answer::read(reply["response"].as_str().unwrap_or(""), tokens);
        if let Some(e) = error {
            failed(e.to_string());
        }
        Ok(answer)
    }
}
