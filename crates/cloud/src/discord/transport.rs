//! Transport seam for Discord REST and webhook calls.
//!
//! Production uses [`HttpTransport`] over `reqwest`; tests can substitute an
//! in-memory mock adapter at this seam without spinning up an HTTP server.
use super::Refusal;
use reqwest::Method;
use serde_json::Value;

#[async_trait::async_trait]
pub(super) trait DiscordTransport: Send + Sync {
    async fn request(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Refusal>;
}

/// Production Discord REST adapter backed by `reqwest`.
pub(super) struct HttpTransport {
    http: reqwest::Client,
    api_origin: String,
}

impl HttpTransport {
    pub(super) fn new(http: reqwest::Client, api_origin: String) -> Self {
        Self { http, api_origin }
    }
}

#[async_trait::async_trait]
impl DiscordTransport for HttpTransport {
    async fn request(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Refusal> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.api_origin));
        if !token.is_empty() {
            request = request.header("authorization", format!("Bot {token}"));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| Refusal::default())?;
        let status = response.status();
        let bytes = crate::auth::bounded_body(response)
            .await
            .map_err(|_| Refusal::default())?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if status.is_success() {
            return Ok(value);
        }
        Err(Refusal {
            status: status.as_u16(),
            code: value["code"].as_i64().unwrap_or(0),
            retry_ms: (status.as_u16() == 429).then(|| {
                let seconds = value["retry_after"].as_f64().unwrap_or(60.0);
                (seconds.clamp(1.0, 3600.0) * 1000.0) as i64
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Recorded = (String, String, Option<Value>);

    struct MockTransport {
        calls: Arc<Mutex<Vec<Recorded>>>,
        reply: Result<Value, Refusal>,
    }

    #[async_trait::async_trait]
    impl DiscordTransport for MockTransport {
        async fn request(
            &self,
            _token: &str,
            method: Method,
            path: &str,
            body: Option<Value>,
        ) -> Result<Value, Refusal> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), path.to_owned(), body));
            self.reply.clone()
        }
    }

    #[tokio::test]
    async fn mock_transport_records_calls_and_surfaces_webhook_refusal() {
        let calls: Arc<Mutex<Vec<Recorded>>> = Default::default();
        let mock = MockTransport {
            calls: calls.clone(),
            reply: Err(Refusal {
                status: 404,
                code: 10015,
                retry_ms: None,
            }),
        };
        let err = mock
            .request("", Method::POST, "/webhooks/w1/tok", None)
            .await
            .unwrap_err();
        assert!(err.webhook_gone());
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(calls.lock().unwrap()[0].1, "/webhooks/w1/tok");
    }
}
