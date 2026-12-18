//! Allowlisted diagnostic events (schema v1). No free-text fields.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DiagEvent {
    pub v: u8,
    pub ts: String,
    pub c: DiagComponent,
    pub ev: DiagEventName,
    #[serde(flatten)]
    pub fields: DiagFields,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagComponent {
    Runner,
    Desktop,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagEventName {
    RunnerStart,
    RunnerReady,
    RunnerStop,
    RequestRejected,
    RequestSlow,
    RunTransition,
    Recovery,
    ProviderFailure,
    SinkDropped,
    DesktopStart,
    RunnerSpawn,
    Attach,
    AttachLost,
    IpcFailed,
    WebviewProcessFailed,
    DesktopExit,
    LoggingDisabled,
    LoggingEnabled,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiagFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attach_gen: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<&'static str>,
}

impl DiagEvent {
    pub const SCHEMA_V: u8 = 1;
    pub const MAX_ENCODED_LEN: usize = 4096;

    pub fn encode_line(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut line = serde_json::to_vec(self)?;
        if line.len() > Self::MAX_ENCODED_LEN {
            return Err(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "diagnostic record too large",
            )));
        }
        line.push(b'\n');
        Ok(line)
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::*;

    #[test]
    fn encoded_line_has_no_free_text_secret_field() {
        let event = DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: "2026-01-01T00:00:00.000Z".into(),
            c: DiagComponent::Runner,
            ev: DiagEventName::ProviderFailure,
            fields: DiagFields {
                code: Some("provider_timeout"),
                provider: Some("openai"),
                ..Default::default()
            },
        };
        let line = String::from_utf8(event.encode_line().unwrap()).unwrap();
        assert!(!line.contains("Bearer"));
        assert!(!line.contains("sk-"));
        assert!(line.contains("provider_timeout"));
        assert!(!line.contains("prompt"));
    }
}
