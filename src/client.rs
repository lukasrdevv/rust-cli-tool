use std::pin::Pin;

use anyhow::{Context, Result, anyhow};
use eventsource_stream::Eventsource;
use futures_util::stream::{Stream, StreamExt};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::debug;

use crate::error::{AppError, redact};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
}

#[derive(Debug)]
pub enum StreamEvent {
    Delta(String),
    Usage(Usage),
    Done,
}

#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    base_url: String,
    token: String,
}

impl ApiClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        Self {
            http: Client::new(),
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    fn redact_err(&self, err: impl std::fmt::Display) -> String {
        redact(&err.to_string(), &self.token)
    }

    pub async fn list_models(&self) -> Result<Vec<String>> {
        let url = format!("{}/models", self.base_url);
        debug!(%url, "GET models");
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| anyhow!(self.redact_err(e)))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(map_api_error(status.as_u16(), &self.redact_err(body)).into());
        }

        let body: Value = resp.json().await.context("parse models response")?;
        let mut ids: Vec<String> = body
            .get("data")
            .and_then(|d| d.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m.get("id").and_then(|id| id.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// Send a tiny non-streaming chat to verify credentials.
    pub async fn test_chat(&self, model: &str) -> Result<()> {
        let url = format!("{}/chat/completions", self.base_url);
        let body = serde_json::json!({
            "model": model,
            "messages": [
                {"role": "user", "content": "Reply with exactly: ok"}
            ],
            "max_tokens": 8,
            "stream": false
        });

        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!(self.redact_err(e)))?;

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(map_api_error(status.as_u16(), &self.redact_err(text)).into());
        }
        Ok(())
    }

    /// Stream a chat completion. Yields text deltas and optional usage.
    pub async fn stream_chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
    ) -> Result<Pin<Box<dyn Stream<Item = Result<StreamEvent>> + Send>>> {
        let url = format!("{}/chat/completions", self.base_url);
        // Keep the body minimal for broad OpenAI-compatible provider support.
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "stream": true
        });

        debug!(%url, model, msgs = messages.len(), "POST chat/completions (stream)");

        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .header("Accept", "text/event-stream")
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!(self.redact_err(e)))?;

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(map_api_error(status.as_u16(), &self.redact_err(text)).into());
        }

        let token = self.token.clone();
        let es = resp.bytes_stream().eventsource();

        let mapped = es.filter_map(move |item| {
            let token = token.clone();
            async move {
                match item {
                    Ok(event) => {
                        let data = event.data.trim();
                        if data.is_empty() {
                            return None;
                        }
                        if data == "[DONE]" {
                            return Some(Ok(StreamEvent::Done));
                        }
                        match parse_sse_data(data) {
                            Ok(Some(ev)) => Some(Ok(ev)),
                            Ok(None) => None,
                            Err(e) => Some(Err(anyhow!(redact(&e.to_string(), &token)))),
                        }
                    }
                    Err(e) => Some(Err(anyhow!(redact(&e.to_string(), &token)))),
                }
            }
        });

        Ok(Box::pin(mapped))
    }
}

fn map_api_error(status: u16, body: &str) -> AppError {
    if status == 401 || status == 403 {
        return AppError::InvalidToken;
    }
    let message = extract_error_message(body).unwrap_or_else(|| body.chars().take(200).collect());
    AppError::Api { status, message }
}

fn extract_error_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(str::to_string)
}

/// Parse one SSE `data:` payload from chat completions.
pub fn parse_sse_data(data: &str) -> Result<Option<StreamEvent>> {
    let v: Value = serde_json::from_str(data).context("invalid SSE JSON")?;

    if let Some(usage) = v.get("usage").filter(|u| !u.is_null()) {
        let u = Usage {
            prompt_tokens: usage
                .get("prompt_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as u32,
            completion_tokens: usage
                .get("completion_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as u32,
            total_tokens: usage
                .get("total_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as u32,
        };
        if u.total_tokens > 0 || u.prompt_tokens > 0 || u.completion_tokens > 0 {
            return Ok(Some(StreamEvent::Usage(u)));
        }
    }

    let content = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("delta"))
        .and_then(|delta| delta.get("content"))
        .and_then(|c| c.as_str());

    if let Some(text) = content
        && !text.is_empty()
    {
        return Ok(Some(StreamEvent::Delta(text.to_string())));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_delta_chunk() {
        let data = r#"{"id":"1","choices":[{"delta":{"content":"Hello"},"index":0}]}"#;
        match parse_sse_data(data).unwrap() {
            Some(StreamEvent::Delta(s)) => assert_eq!(s, "Hello"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn parse_usage_chunk() {
        let data = r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}"#;
        match parse_sse_data(data).unwrap() {
            Some(StreamEvent::Usage(u)) => {
                assert_eq!(u.prompt_tokens, 10);
                assert_eq!(u.completion_tokens, 5);
                assert_eq!(u.total_tokens, 15);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn parse_empty_delta() {
        let data = r#"{"choices":[{"delta":{},"index":0}]}"#;
        assert!(parse_sse_data(data).unwrap().is_none());
    }

    #[test]
    fn redact_hides_token() {
        let s = redact("Bearer sk-secret-abc failed", "sk-secret-abc");
        assert!(!s.contains("sk-secret-abc"));
        assert!(s.contains("***"));
    }
}
