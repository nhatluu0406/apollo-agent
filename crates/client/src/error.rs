use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("{code}: {message}")]
    Api { code: String, message: String },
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
        }
    }

    pub fn code(&self) -> &str {
        match self {
            Self::Api { code, .. } => code,
            Self::Http(err) if err.is_timeout() || err.is_connect() || err.is_request() => {
                "transport_interrupted"
            }
            Self::Http(_) => "transport_interrupted",
            Self::Json(_) => "invalid_request",
            Self::Other(_) => "internal_error",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Api { message, .. } => message.clone(),
            Self::Http(e) => e.to_string(),
            Self::Json(e) => e.to_string(),
            Self::Other(e) => e.to_string(),
        }
    }

    pub fn parse_api_body(text: &str) -> Self {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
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
                return Self::Api {
                    code: code.to_string(),
                    message,
                };
            }
        }
        Self::api("invalid_request", text)
    }
}
