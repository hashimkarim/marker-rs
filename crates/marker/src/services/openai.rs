use pyext::env;
use serde_json::{Value, json};
use surya::http::{agent, post_again};
use ureq::Agent;

use super::{Answer, BASE64, BaseService, Failure, Question, Service, required, webp};
use crate::config::Config;
use crate::{Result, settings};

settings! {
    OpenAIService {
        openai_base_url: Option<String> = Some("https://api.openai.com/v1".into()),
        openai_model: Option<String> = Some("gpt-5-mini".into()),
        openai_api_key: Option<String> = None,
        /// `png` is more widely understood.
        openai_image_format: Option<String> = Some("webp".into()),
    }
}

settings! {
    AzureOpenAIService {
        azure_endpoint: Option<String> = None,
        azure_api_key: Option<String> = None,
        azure_api_version: Option<String> = None,
        deployment_name: Option<String> = None,
    }
}

settings! {
    OpenRouterService {
        openrouter_base_url: Option<String> = Some("https://openrouter.ai/api/v1".into()),
        openrouter_model: Option<String> = Some("google/gemini-3.5-flash".into()),
        openrouter_api_key: Option<String> = None,
        openrouter_image_format: Option<String> = Some("webp".into()),
        /// Some models have no provider that keeps no data.
        openrouter_allow_data_collection: bool = true,
    }
}

/// OpenAI's service and those with the same interface.
pub struct OpenAi {
    base: BaseService,
    agent: Agent,
    /// For messages.
    name: &'static str,
    url: String,
    headers: Vec<(&'static str, String)>,
    model: String,
    image_format: String,
    allows_data_collection: bool,
}

impl OpenAi {
    pub fn new(base: BaseService, config: &Config) -> Result<Self> {
        let own = OpenAIService::new(config)?;
        let values = [
            ("openai_base_url", own.openai_base_url),
            ("openai_model", own.openai_model),
            ("openai_api_key", own.openai_api_key),
            ("openai_image_format", own.openai_image_format),
        ];
        let [url, model, key, image_format] = required("OpenAIService", values)?;
        Ok(Self::with_key(base, "OpenAI", &url, model, &key, image_format))
    }

    pub fn on_openrouter(base: BaseService, config: &Config) -> Result<Self> {
        let own = OpenRouterService::new(config)?;
        let key = own.openrouter_api_key.filter(|k| !k.is_empty());
        let values = [
            ("openrouter_base_url", own.openrouter_base_url),
            ("openrouter_model", own.openrouter_model),
            ("openrouter_api_key", key.or_else(|| env::var("OPENROUTER_API_KEY").filter(|k| !k.is_empty()))),
            ("openrouter_image_format", own.openrouter_image_format),
        ];
        let [url, model, key, image_format] = required("OpenRouterService", values)?;
        let service = Self::with_key(base, "OpenRouter", &url, model, &key, image_format);
        Ok(OpenAi { allows_data_collection: own.openrouter_allow_data_collection, ..service })
    }

    pub fn on_azure(base: BaseService, config: &Config) -> Result<Self> {
        let own = AzureOpenAIService::new(config)?;
        let values = [
            ("azure_endpoint", own.azure_endpoint),
            ("azure_api_key", own.azure_api_key),
            ("azure_api_version", own.azure_api_version),
            ("deployment_name", own.deployment_name),
        ];
        let [endpoint, key, version, model] = required("AzureOpenAIService", values)?;
        let endpoint = endpoint.trim_end_matches('/');
        let url = format!("{endpoint}/openai/deployments/{model}/chat/completions?api-version={version}");
        Ok(OpenAi {
            agent: agent(base.timeout()),
            base,
            name: "Azure OpenAI",
            url,
            headers: vec![("api-key", key)],
            model,
            image_format: "webp".into(),
            allows_data_collection: false,
        })
    }

    fn with_key(
        base: BaseService,
        name: &'static str,
        url: &str,
        model: String,
        key: &str,
        image_format: String,
    ) -> Self {
        let mut headers = vec![("Authorization", format!("Bearer {key}"))];
        for (header, variable) in [("OpenAI-Organization", "OPENAI_ORG_ID"), ("OpenAI-Project", "OPENAI_PROJECT_ID")] {
            headers.extend(env::var(variable).map(|value| (header, value)));
        }
        let url = format!("{}/chat/completions", url.trim_end_matches('/'));
        let agent = agent(base.timeout());
        OpenAi { base, agent, name, url, headers, model, image_format, allows_data_collection: false }
    }

    fn read(&self, question: &Question, reply: &Value) -> std::result::Result<Answer, Failure> {
        let choices = reply["choices"].as_array().filter(|c| !c.is_empty()).ok_or("no choices".to_owned())?;
        for choice in choices {
            match choice["finish_reason"].as_str() {
                Some("length") => return Err("the answer was cut off at the length limit".to_owned().into()),
                Some("content_filter") => {
                    return Err("the answer was rejected by the content filter".to_owned().into());
                }
                _ => {}
            }
            let message = &choice["message"];
            let is_refusal = message["refusal"].as_str().is_some_and(|r| !r.is_empty());
            if let Some(text) = message["content"].as_str().filter(|t| !t.is_empty() && !is_refusal) {
                let value = serde_json::from_str(text).map_err(|e| e.to_string())?;
                let is_valid = question.schema.validate(&value).is_some();
                is_valid.then_some(()).ok_or_else(|| format!("not a {}: {value}", question.schema.0))?;
            }
        }
        let text = choices[0]["message"]["content"].as_str().unwrap_or("");
        let (answer, error) = Answer::read(text, reply["usage"]["total_tokens"].as_i64().unwrap_or(0));
        if let Some(e) = error {
            crate::log::error(&format!("{} inference failed: {e}", self.name));
        }
        Ok(answer)
    }

    /// The image as a `data:` address.
    fn data_url(&self, image: &imgops::Rgb) -> Result<String> {
        use base64::Engine;
        let format = &self.image_format;
        let bytes = match format.to_lowercase().as_str() {
            "webp" => webp(image)?,
            "png" => surya::encode_png(image),
            "jpeg" => imgops::encode_jpeg(image),
            _ => return Err(format!("unknown file extension: {format}").into()),
        };
        Ok(format!("data:image/{format};base64,{}", BASE64.encode(bytes)))
    }
}

impl Service for OpenAi {
    fn ask(&self, question: &Question) -> Result<Answer> {
        let mut content = Vec::new();
        for image in &question.images {
            content.push(json!({"type": "image_url", "image_url": {"url": self.data_url(image)?}}));
        }
        content.push(json!({"type": "text", "text": question.prompt}));
        let mut body = json!({
            "messages": [{"role": "user", "content": content}],
            "model": self.model,
            "response_format": {"type": "json_schema", "json_schema": question.schema.of_service("openai")},
            "stream": false,
        });
        if self.allows_data_collection {
            body["provider"] = json!({"data_collection": "allow"});
        }
        let mut headers = vec![("X-Title", "Marker"), ("HTTP-Referer", "https://github.com/datalab-to/marker")];
        headers.extend(self.headers.iter().map(|(name, value)| (*name, value.as_str())));
        Ok(self
            .base
            .insist(self.name, || self.read(question, &post_again(&self.agent, &self.url, &headers, &body, 2)?)))
    }
}
