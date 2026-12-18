use apollo_client::ClientError;
use serde_json::{json, Value};
use thiserror::Error;

/// Hard launcher failures before or during L1–L5 that abort startup.
#[derive(Debug, Error)]
pub enum LaunchError {
    #[error("{code}: {message}")]
    Typed {
        code: String,
        message: String,
        details: Value,
    },
}

impl LaunchError {
    pub fn typed(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Typed {
            code: code.into(),
            message: message.into(),
            details: json!({}),
        }
    }

    pub fn typed_with_details(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        Self::Typed {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    pub fn code(&self) -> &str {
        match self {
            Self::Typed { code, .. } => code,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Typed { message, .. } => message,
        }
    }

    pub fn details(&self) -> &Value {
        match self {
            Self::Typed { details, .. } => details,
        }
    }

    pub fn from_client(err: &ClientError) -> Self {
        Self::typed_with_details(
            err.code(),
            err.message(),
            err.details().cloned().unwrap_or_else(|| json!({})),
        )
    }
}

/// Contract attach observation (section 2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachState {
    Attached,
    /// The owner asked this Desktop to stop the runner and the outcome is not settled (3.3).
    Stopping,
    Draining,
    Stopped,
    Stale,
    Incompatible,
    ProfileError,
    /// Startup poll deadline without discovery or child exit (2.6 step 5).
    Disconnected,
}

impl AttachState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Attached => "attached",
            Self::Stopping => "stopping",
            Self::Draining => "draining",
            Self::Stopped => "stopped",
            Self::Stale => "stale",
            Self::Incompatible => "incompatible",
            Self::ProfileError => "profile_error",
            Self::Disconnected => "disconnected",
        }
    }
}
