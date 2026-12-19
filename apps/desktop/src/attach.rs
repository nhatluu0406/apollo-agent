//! L4 attach — ApiClient::connect mapped to AttachState (contract 2.5).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::protocol::{Range, Version, PROTOCOL_RANGE};
use apollo_core::wire::{Capabilities, ServiceState, Status};
use apollo_core::DB_SCHEMA_VERSION;
use serde::Serialize;
use uuid::Uuid;

use crate::error::AttachState;

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Successful attach generation stored by the launcher/bridge.
pub struct AttachGeneration {
    pub g: u64,
    pub client: ApiClient,
    /// The root that was attached. A later generation attaches the same root again.
    pub profile_root: PathBuf,
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub runner_pid: u32,
    pub negotiated: Version,
    pub capabilities: Capabilities,
    pub service_version: String,
    pub schema_version: i64,
    pub protocol_range: Range,
}

/// Display-safe attach summary (no bearer/CA/port/PID).
#[derive(Debug, Clone, Serialize)]
pub struct AttachView {
    pub state: String,
    pub g: Option<u64>,
    pub profile_root_display: String,
    pub profile_id: Option<Uuid>,
    pub instance_id: Option<Uuid>,
    pub service_version: Option<String>,
    pub schema_version: Option<i64>,
    pub protocol_range: Option<Range>,
    pub negotiated: Option<Version>,
    pub features: Option<std::collections::BTreeMap<String, bool>>,
    pub runner_owned_by_desktop: bool,
    pub warnings: Vec<&'static str>,
    /// Only in `incompatible`. The other runner fields never describe the rejected runner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incompatible: Option<Incompatibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The runner that a handshake rejected, as its authenticated status named itself.
#[derive(Debug, Clone, Default)]
pub struct RejectedRunner {
    pub service_version: Option<String>,
    pub protocol_range: Option<Range>,
    pub schema_version: Option<i64>,
}

/// Both sides of a rejected handshake (contract 2.5). A runner field that was not proven is null.
#[derive(Debug, Clone, Serialize)]
pub struct Incompatibility {
    pub desktop_version: &'static str,
    pub desktop_range: Range,
    pub desktop_schema_version: i64,
    pub runner_version: Option<String>,
    pub runner_range: Option<Range>,
    pub runner_schema_version: Option<i64>,
}

impl Incompatibility {
    pub fn of(state: AttachState, rejected: Option<&RejectedRunner>) -> Option<Self> {
        if state != AttachState::Incompatible {
            return None;
        }
        let runner = rejected.cloned().unwrap_or_default();
        Some(Self {
            desktop_version: env!("CARGO_PKG_VERSION"),
            desktop_range: PROTOCOL_RANGE,
            desktop_schema_version: DB_SCHEMA_VERSION,
            runner_version: runner.service_version,
            runner_range: runner.protocol_range,
            runner_schema_version: runner.schema_version,
        })
    }
}

pub struct AttachObservation {
    /// Set when `state` is `Incompatible` and the handshake named the runner.
    pub rejected: Option<RejectedRunner>,
    pub state: AttachState,
    pub generation: Option<AttachGeneration>,
    pub code: Option<String>,
    pub message: String,
}

impl AttachObservation {
    pub fn to_view(
        &self,
        profile_root: &Path,
        runner_owned_by_desktop: bool,
        warnings: &[&'static str],
    ) -> AttachView {
        let (
            g,
            profile_id,
            instance_id,
            service_version,
            schema_version,
            protocol_range,
            negotiated,
            features,
        ) = if let Some(gen) = self.generation.as_ref() {
            (
                Some(gen.g),
                Some(gen.profile_id),
                Some(gen.instance_id),
                Some(gen.service_version.clone()),
                Some(gen.schema_version),
                Some(gen.protocol_range),
                Some(gen.negotiated),
                Some(gen.capabilities.features.clone()),
            )
        } else {
            (None, None, None, None, None, None, None, None)
        };
        AttachView {
            state: self.state.as_str().to_string(),
            g,
            profile_root_display: profile_root.display().to_string(),
            profile_id,
            instance_id,
            service_version,
            schema_version,
            protocol_range,
            negotiated,
            features,
            runner_owned_by_desktop,
            warnings: warnings.to_vec(),
            incompatible: Incompatibility::of(self.state, self.rejected.as_ref()),
            code: self.code.clone(),
            message: if self.message.is_empty() {
                None
            } else {
                Some(self.message.clone())
            },
        }
    }
}

/// Map a `ClientError` from connect/bootstrap onto the contract attach table.
pub fn map_connect_error(err: &ClientError, discovery_present: bool) -> AttachObservation {
    let code = err.code();
    match code {
        "protocol_major_incompatible" | "protocol_minor_unsupported" => AttachObservation {
            rejected: err.details().map(rejected_from),
            state: AttachState::Incompatible,
            generation: None,
            code: Some(code.to_string()),
            message: err.message(),
        },
        "profile_mismatch"
        | "profile_acl_unsafe"
        | "profile_path_reparse_point"
        | "profile_owner_mismatch"
        | "profile_identity_missing"
        | "profile_path_missing"
        | "profile_locked" => AttachObservation {
            rejected: None,
            state: AttachState::ProfileError,
            generation: None,
            code: Some(code.to_string()),
            message: err.message(),
        },
        "discovery_unreadable" if !discovery_present => AttachObservation {
            rejected: None,
            state: AttachState::Stopped,
            generation: None,
            code: Some(code.to_string()),
            message: "Runner is stopped".into(),
        },
        "discovery_unreadable"
        | "transport_interrupted"
        | "invalid_credential"
        | "invalid_host"
        | "service_unavailable" => AttachObservation {
            rejected: None,
            state: if discovery_present {
                AttachState::Stale
            } else {
                AttachState::Stopped
            },
            generation: None,
            code: Some(code.to_string()),
            message: err.message(),
        },
        _ => AttachObservation {
            rejected: None,
            state: if discovery_present {
                AttachState::Stale
            } else {
                AttachState::Stopped
            },
            generation: None,
            code: Some(code.to_string()),
            message: err.message(),
        },
    }
}

fn rejected_from(details: &serde_json::Value) -> RejectedRunner {
    let field = |name: &str| details.get(name);
    RejectedRunner {
        service_version: field("service_version")
            .and_then(|v| v.as_str())
            .map(String::from),
        protocol_range: field("protocol_range")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        schema_version: field("schema_version").and_then(|v| v.as_i64()),
    }
}

fn rejected_status(status: &Status) -> Option<RejectedRunner> {
    Some(RejectedRunner {
        service_version: Some(status.service_version.clone()),
        protocol_range: Some(status.protocol_range),
        schema_version: Some(status.schema_version),
    })
}

fn discovery_file_present(root: &Path) -> bool {
    root.join("runtime").join("endpoint.json").is_file()
}

/// Attempt attach via `ApiClient::connect`, then status/capabilities (2.5).
pub async fn try_attach(root: &Path) -> AttachObservation {
    let present = discovery_file_present(root);
    if !present {
        return AttachObservation {
            rejected: None,
            state: AttachState::Stopped,
            generation: None,
            code: None,
            message: "Runner is stopped".into(),
        };
    }

    let client = match ApiClient::connect(root).await {
        Ok(client) => client,
        Err(err) => return map_connect_error(&err, true),
    };

    let status = match client.status().await {
        Ok(env) => env.data,
        Err(err) => return map_connect_error(&err, true),
    };

    if let Some(obs) = classify_status(&status) {
        return obs;
    }

    let negotiated = client.negotiated_version();
    let caps = match client.capabilities(negotiated).await {
        Ok(env) => env.data,
        Err(err) => return map_connect_error(&err, true),
    };

    let discovery = client.discovery();
    let g = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    AttachObservation {
        rejected: None,
        state: AttachState::Attached,
        generation: Some(AttachGeneration {
            g,
            client,
            profile_root: root.to_path_buf(),
            profile_id: discovery.profile_id,
            instance_id: discovery.instance_id,
            runner_pid: discovery.pid,
            negotiated,
            capabilities: caps,
            service_version: status.service_version,
            schema_version: status.schema_version,
            protocol_range: status.protocol_range,
        }),
        code: None,
        message: String::new(),
    }
}

fn classify_status(status: &Status) -> Option<AttachObservation> {
    if status.schema_version > DB_SCHEMA_VERSION {
        return Some(AttachObservation {
            rejected: rejected_status(status),
            state: AttachState::Incompatible,
            generation: None,
            code: Some("schema_version_unsupported".into()),
            message: format!(
                "runner schema_version {} is above Desktop maximum {}",
                status.schema_version, DB_SCHEMA_VERSION
            ),
        });
    }
    // Defensive: connect already negotiated, but keep the contract table explicit.
    if status.protocol_range.major != PROTOCOL_RANGE.major {
        return Some(AttachObservation {
            rejected: rejected_status(status),
            state: AttachState::Incompatible,
            generation: None,
            code: Some("protocol_major_incompatible".into()),
            message: "protocol major incompatible".into(),
        });
    }
    match status.state {
        ServiceState::Draining => Some(AttachObservation {
            rejected: None,
            state: AttachState::Draining,
            generation: None,
            code: None,
            message: "Runner is stopping".into(),
        }),
        ServiceState::Ready => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_client::ClientError;
    use serde_json::json;

    #[test]
    fn maps_protocol_errors_to_incompatible() {
        let err = ClientError::api("protocol_minor_unsupported", "disjoint");
        let obs = map_connect_error(&err, true);
        assert_eq!(obs.state, AttachState::Incompatible);
    }

    #[test]
    fn maps_profile_mismatch_to_profile_error() {
        let err = ClientError::api("profile_mismatch", "ids differ");
        let obs = map_connect_error(&err, true);
        assert_eq!(obs.state, AttachState::ProfileError);
    }

    #[test]
    fn maps_transport_with_discovery_to_stale() {
        let err = ClientError::api("transport_interrupted", "tls");
        let obs = map_connect_error(&err, true);
        assert_eq!(obs.state, AttachState::Stale);
    }

    #[test]
    fn maps_missing_discovery_code_to_stopped() {
        let err = ClientError::api_with_details("discovery_unreadable", "missing", json!({}));
        let obs = map_connect_error(&err, false);
        assert_eq!(obs.state, AttachState::Stopped);
    }
}
