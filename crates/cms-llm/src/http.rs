//! The HTTP client shared by the providers: timeouts, retries with jittered
//! backoff that honour `retry-after`, and key scrubbing on errors.

use std::time::Duration;

use crate::{ApiKey, LlmError};

#[derive(Debug, Clone)]
pub struct HttpOptions {
    /// Whole-request cap (a long streamed turn can take minutes).
    pub timeout: Duration,
    pub connect_timeout: Duration,
    /// Longest silence between streamed bytes.
    pub read_timeout: Duration,
    /// Retries after the first attempt (429, 408, 409, 5xx, transport errors).
    pub max_retries: u32,
    /// First backoff; doubled per attempt, plus up to 50% jitter.
    pub base_delay: Duration,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(120),
            max_retries: 3,
            base_delay: Duration::from_millis(500),
        }
    }
}

impl HttpOptions {
    pub(crate) fn client(&self) -> Result<reqwest::Client, LlmError> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout)
            .read_timeout(self.read_timeout)
            // Provider calls never go through an environment proxy: the egress
            // allow-list is enforced by the network, not by HTTP_PROXY.
            .no_proxy()
            .build()
            .map_err(|e| LlmError::Config(format!("building the HTTP client: {e}")))
    }
}

fn scrub(key: Option<&ApiKey>, text: &str) -> String {
    match key {
        Some(k) => k.scrub(text),
        None => text.to_string(),
    }
}

/// Sends `build()` until it succeeds or retries run out.
pub(crate) async fn send_with_retry(
    opts: &HttpOptions,
    key: Option<&ApiKey>,
    build: impl Fn() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, LlmError> {
    let mut delay = opts.base_delay;
    let mut attempt = 0;
    loop {
        let last = attempt >= opts.max_retries;
        let wait = match build().send().await {
            Ok(r) if r.status().is_success() => return Ok(r),
            Ok(r) => {
                let status = r.status().as_u16();
                let retry_after = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(Duration::from_secs);
                let retryable = matches!(status, 408 | 409 | 429) || status >= 500;
                if !retryable || last {
                    let body = r.text().await.unwrap_or_default();
                    let body: String = scrub(key, &body).chars().take(2000).collect();
                    return Err(LlmError::Http { status, body });
                }
                tracing::warn!(status, attempt, "LLM provider call failed; retrying");
                retry_after.unwrap_or(delay)
            }
            Err(e) if !last => {
                tracing::warn!(attempt, error = %scrub(key, &e.to_string()), "LLM provider unreachable; retrying");
                delay
            }
            Err(e) => return Err(LlmError::Transport(scrub(key, &e.to_string()))),
        };
        let jitter = wait.mul_f64(rand::random::<f64>() * 0.5);
        tokio::time::sleep(wait + jitter).await;
        delay *= 2;
        attempt += 1;
    }
}
