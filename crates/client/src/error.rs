use apollo_core::wire::Snapshot;
use serde_json::{json, Value};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("{code}: {message}")]
    Api {
        code: String,
        message: String,
        details: Value,
    },
    /// A failed response without a typed error envelope. Holds the raw body for local diagnostics.
    #[error("invalid_request: {0}")]
    UntypedResponse(String),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl ClientError {
    pub fn api(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Api {
            code: code.into(),
            message: message.into(),
            details: json!({}),
        }
    }

    pub fn api_with_details(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        Self::Api {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    pub fn code(&self) -> &str {
        match self {
            Self::Api { code, .. } => code,
            Self::Http(err) if err.is_timeout() || err.is_connect() || err.is_request() => {
                "transport_interrupted"
            }
            Self::Http(_) => "transport_interrupted",
            Self::UntypedResponse(_) | Self::Json(_) => "invalid_request",
            Self::Other(_) => "internal_error",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Api { message, .. } => message.clone(),
            Self::UntypedResponse(body) => body.clone(),
            Self::Http(e) => e.to_string(),
            Self::Json(e) => e.to_string(),
            Self::Other(e) => e.to_string(),
        }
    }

    pub fn details(&self) -> Option<&Value> {
        match self {
            Self::Api { details, .. } => Some(details),
            _ => None,
        }
    }

    /// Extracts `(current_cursor_seq, min_retained_seq)` when `self.code() == "cursor_expired"`.
    pub fn cursor_expired_details(&self) -> Option<(i64, i64)> {
        if self.code() != "cursor_expired" {
            return None;
        }
        let details = self.details()?;
        let current = details.get("current_cursor_seq")?.as_i64()?;
        let min_retained = details.get("min_retained_seq")?.as_i64()?;
        Some((current, min_retained))
    }

    /// Extracts the terminal `Snapshot` from `details` when `self.code() == "already_terminal"`.
    pub fn already_terminal_snapshot(&self) -> Option<Snapshot> {
        if self.code() != "already_terminal" {
            return None;
        }
        let details = self.details()?;
        serde_json::from_value(details.clone()).ok()
    }

    pub fn parse_api_body(text: &str) -> Self {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            if let Some(code) = value
                .pointer("/error/code")
                .and_then(|v| v.as_str())
                .filter(|c| !c.is_empty())
            {
                let message = value
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or(code)
                    .to_string();
                let details = value
                    .pointer("/error/details")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                return Self::Api {
                    code: code.to_string(),
                    message,
                    details,
                };
            }
        }
        Self::UntypedResponse(text.to_string())
    }
}
