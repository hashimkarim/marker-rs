//! JSON over HTTP, with the retries of OpenAI's and similar clients.

use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::http::HeaderMap;

/// A request that got no usable answer.
#[derive(Debug)]
pub struct HttpError {
    /// The status, or none if there was no answer at all.
    pub status: Option<u16>,
    pub headers: HeaderMap,
    pub message: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(status) => write!(f, "Error code: {status} - {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for HttpError {}

/// An agent that waits for each step of a request for at most `timeout`.
pub fn agent(timeout: Duration) -> Agent {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .timeout_recv_body(Some(timeout))
        .max_idle_connections_per_host(128);
    config.build().into()
}

/// The body of a successful answer.
pub fn post(agent: &Agent, url: &str, headers: &[(&str, &str)], body: &Value) -> Result<Value, HttpError> {
    let failed = |message: String| HttpError { status: None, headers: HeaderMap::new(), message };
    let mut request = agent.post(url).header("Content-Type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut answer = request.send(body.to_string()).map_err(|e| failed(format!("Connection error: {e}")))?;
    let text = answer.body_mut().with_config().limit(u64::MAX).read_to_string();
    let text = text.map_err(|e| failed(format!("Connection error: {e}")))?;
    if !answer.status().is_success() {
        let status = Some(answer.status().as_u16());
        return Err(HttpError { status, headers: answer.headers().clone(), message: text });
    }
    serde_json::from_str(&text).map_err(|e| failed(format!("not JSON: {e}")))
}

impl HttpError {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// Whether OpenAI's and Anthropic's clients try again.
    fn is_passing(&self) -> bool {
        match (self.header("x-should-retry"), self.status) {
            (Some("true"), _) => true,
            (Some("false"), _) => false,
            (_, Some(status)) => matches!(status, 408 | 409 | 429) || status >= 500,
            (_, None) => true,
        }
    }

    /// How long they wait before that.
    fn delay(&self, retry: u32) -> Duration {
        let ms = || self.header("retry-after-ms")?.parse::<f64>().ok().map(|ms| ms / 1000.0);
        let asked = ms().or_else(|| self.header("retry-after")?.parse().ok());
        let own = (0.5 * 2f64.powi(retry as i32)).min(8.0);
        Duration::from_secs_f64(asked.filter(|s| *s > 0.0 && *s <= 60.0).unwrap_or(own))
    }
}

/// [`post`] with up to `retries` more tries when the failure may pass.
pub fn post_again(
    agent: &Agent,
    url: &str,
    headers: &[(&str, &str)],
    body: &Value,
    retries: u32,
) -> Result<Value, HttpError> {
    let mut retry = 0;
    loop {
        match post(agent, url, headers, body) {
            Err(e) if retry < retries && e.is_passing() => std::thread::sleep(e.delay(retry)),
            answer => return answer,
        }
        retry += 1;
    }
}
