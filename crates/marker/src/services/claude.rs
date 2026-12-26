use pyext::env;
use serde_json::{Value, json};
use surya::http::{agent, post_again};
use ureq::Agent;

use super::{Answer, BaseService, Failure, Question, Service, Usage, required, webp_base64};
use crate::config::Config;
use crate::{Result, settings};

settings! {
    ClaudeService {
        claude_model_name: Option<String> = Some("claude-opus-4-8".into()),
        claude_api_key: Option<String> = None,
        max_claude_tokens: usize = 8192,
    }
}

pub struct Claude {
    base: BaseService,
    agent: Agent,
    url: String,
    model: String,
    key: String,
    max_tokens: usize,
}

impl Claude {
    pub fn new(base: BaseService, config: &Config) -> Result<Self> {
        let own = ClaudeService::new(config)?;
        let [model, key] = required(
            "ClaudeService",
            [("claude_model_name", own.claude_model_name), ("claude_api_key", own.claude_api_key)],
        )?;
        let host = env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into());
        let url = format!("{}/v1/messages", host.trim_end_matches('/'));
        Ok(Claude { agent: agent(base.timeout()), base, url, model, key, max_tokens: own.max_claude_tokens })
    }

    fn read(question: &Question, reply: &Value) -> std::result::Result<Answer, Failure> {
        let texts = reply["content"].as_array().ok_or("no content".to_owned())?;
        let texts = texts.iter().filter(|part| part["type"] == "text");
        let read = |part: &Value| {
            let value = serde_json::from_str(part["text"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
            question.schema.validate(&value).ok_or_else(|| format!("not a {}: {value}", question.schema.0))
        };
        let values: Vec<Value> = texts.map(read).collect::<std::result::Result<_, _>>()?;
        let usage = &reply["usage"];
        let tokens = usage["input_tokens"].as_i64().zip(usage["output_tokens"].as_i64());
        let usage = tokens.map_or(Usage::default(), |(input, output)| Usage::once(input + output));
        let value = values.into_iter().next().unwrap_or_else(|| {
            let reason = reply["stop_reason"].as_str().unwrap_or("None");
            crate::log::warning(&format!("Claude returned no parsed output (stop_reason={reason})"));
            json!({})
        });
        Ok(Answer { value, usage })
    }
}

impl Service for Claude {
    fn ask(&self, question: &Question) -> Result<Answer> {
        let mut content = Vec::new();
        for image in &question.images {
            let source = json!({"type": "base64", "media_type": "image/webp", "data": webp_base64(image)?});
            content.push(json!({"type": "image", "source": source}));
        }
        content.push(json!({"type": "text", "text": question.prompt}));
        let body = json!({
            "max_tokens": self.max_tokens,
            "messages": [{"role": "user", "content": content}],
            "model": self.model,
            "output_config": {
                "format": {"schema": question.schema.of_service("claude"), "type": "json_schema"},
            },
        });
        let headers = [("X-Api-Key", self.key.as_str()), ("anthropic-version", "2023-06-01")];
        Ok(self
            .base
            .insist("Claude", || Self::read(question, &post_again(&self.agent, &self.url, &headers, &body, 2)?)))
    }
}
