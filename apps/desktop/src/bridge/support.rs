//! Local diagnostics in Settings and the support summary (bridge contract 4.7, O1.3).
//!
//! The preference is the shared `diagnostics.pref`. Every writer checks it under a read handle
//! while it appends, and a change takes an exclusive handle, so a confirmed Off means that no
//! later append in either process can pass. Settings shows a state only after that confirmation.

use apollo_client::diagnostics::{
    create_explicit_pref, inspect_pref_settled, update_pref_exclusive, ExclusiveUpdateResult,
    PrefEpoch, PrefReading,
};
use apollo_core::diagnostics::{PrefRecord, PrefState, PrefWriter};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use tauri::ipc::Request;
use tauri::{State, WebviewWindow};

use super::live::view;
use super::{accept, Bridge, BridgeError, Disposition, NoArgs};
use crate::diagnostics::{DiagnosticsHandle, LogFiles, LogsObservation};
use crate::support::{safe_code, safe_version};

/// What Settings shows. `preference` is what the writers find in the file now.
#[derive(Debug, Serialize)]
pub struct DiagnosticsView {
    /// `on`, `off`, `unavailable` or `busy`.
    preference: &'static str,
    /// For `unavailable`: `missing`, `invalid` or `unsafe`.
    reason: Option<&'static str>,
    /// Whether choosing On or Off can take effect: a valid file, or a missing one.
    can_choose: bool,
    changed_at: Option<String>,
    /// `running` when this Desktop started its writer, otherwise `not_started`.
    desktop_writer: &'static str,
    /// Always `unknown`: the Desktop cannot observe the runner writer, only its files.
    runner_writer: &'static str,
    logs: LogsObservation,
    desktop_version: &'static str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetArgs {
    enabled: bool,
}

#[tauri::command]
pub(super) async fn diagnostics_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<DiagnosticsView, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let handle = handle(&bridge)?;
    blocking(move || {
        let reading = inspect_pref_settled(&handle.pref_path());
        Ok(view_of(&handle, reading))
    })
    .await
}

/// Turn local diagnostics On or Off. The answer is the confirmed state, or an error that says
/// whether anything may have changed.
#[tauri::command]
pub(super) async fn diagnostics_set(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<DiagnosticsView, BridgeError> {
    let SetArgs { enabled } = accept(&window, &request)?;
    let handle = handle(&bridge)?;
    let _turn = bridge.diagnostics_update.lock().await;
    let wanted = if enabled {
        PrefState::On
    } else {
        PrefState::Off
    };
    let result = blocking(move || change(&handle, wanted)).await;
    if let Err(error) = &result {
        bridge.record_error(&error.code);
    }
    result
}

fn change(handle: &DiagnosticsHandle, wanted: PrefState) -> Result<DiagnosticsView, BridgeError> {
    let path = handle.pref_path();
    let secs = utc_secs();
    let confirmed = match inspect_pref_settled(&path) {
        PrefReading::Valid(_) => {
            let record = PrefRecord {
                state: wanted,
                updated_utc_secs: secs,
                writer: PrefWriter::Desktop,
                generation: 0,
            };
            match update_pref_exclusive(&path, record, secs) {
                ExclusiveUpdateResult::Confirmed(epoch) => epoch,
                ExclusiveUpdateResult::SharingExhausted => return Err(busy()),
                ExclusiveUpdateResult::IoFailed => return Err(unconfirmed()),
            }
        }
        // The owner's explicit choice restores a missing file. It never replaces one.
        PrefReading::Missing => {
            create_explicit_pref(&path, wanted, secs).ok_or_else(unconfirmed)?
        }
        PrefReading::Busy => return Err(busy()),
        PrefReading::Unsafe | PrefReading::Invalid => return Err(unavailable()),
    };
    if confirmed.state == PrefState::On {
        handle.emit_logging_enabled(confirmed);
    }
    Ok(view_of(handle, PrefReading::Valid(confirmed)))
}

fn view_of(handle: &DiagnosticsHandle, reading: PrefReading) -> DiagnosticsView {
    let (preference, reason, epoch) = describe(reading);
    DiagnosticsView {
        preference,
        reason,
        can_choose: matches!(reading, PrefReading::Valid(_) | PrefReading::Missing),
        changed_at: epoch.and_then(|epoch| utc_text(epoch.updated_utc_secs)),
        desktop_writer: if handle.writer_started() {
            "running"
        } else {
            "not_started"
        },
        runner_writer: "unknown",
        logs: handle.observe_logs(),
        desktop_version: env!("CARGO_PKG_VERSION"),
    }
}

fn describe(reading: PrefReading) -> (&'static str, Option<&'static str>, Option<PrefEpoch>) {
    match reading {
        PrefReading::Valid(epoch) if epoch.state == PrefState::On => ("on", None, Some(epoch)),
        PrefReading::Valid(epoch) => ("off", None, Some(epoch)),
        PrefReading::Missing => ("unavailable", Some("missing"), None),
        PrefReading::Invalid => ("unavailable", Some("invalid"), None),
        PrefReading::Unsafe => ("unavailable", Some("unsafe"), None),
        PrefReading::Busy => ("busy", None, None),
    }
}

fn handle(bridge: &Bridge) -> Result<DiagnosticsHandle, BridgeError> {
    bridge.diagnostics.clone().ok_or_else(|| {
        BridgeError::rejected(
            "diagnostics_unavailable",
            "Local diagnostics are not available in this window.",
        )
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, BridgeError> + Send + 'static,
) -> Result<T, BridgeError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(unconfirmed()))
}

fn busy() -> BridgeError {
    BridgeError::rejected(
        "diagnostics_pref_busy",
        "The diagnostics setting is in use. Nothing changed.",
    )
}

fn unavailable() -> BridgeError {
    BridgeError::rejected(
        "diagnostics_pref_unavailable",
        "The diagnostics setting cannot be read, so Apollo did not change it.",
    )
}

fn unconfirmed() -> BridgeError {
    BridgeError {
        disposition: Disposition::Unknown,
        ..BridgeError::rejected(
            "diagnostics_pref_unconfirmed",
            "Apollo could not confirm the change. Check the setting again.",
        )
    }
}

fn utc_secs() -> u32 {
    u32::try_from(Utc::now().timestamp()).unwrap_or(0)
}

fn utc_text(secs: u32) -> Option<String> {
    (secs > 0)
        .then(|| DateTime::<Utc>::from_timestamp(i64::from(secs), 0))
        .flatten()
        .map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// The support summary: versions, states, identifiers and typed codes. No secret, path, goal, key
/// or content, and no text that a runner or the system wrote.
#[tauri::command]
pub(super) async fn diagnostics_copy(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<String, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let local = match bridge.diagnostics.clone() {
        Some(handle) => {
            let read = handle.clone();
            let reading = blocking(move || Ok(inspect_pref_settled(&read.pref_path()))).await?;
            Some(view_of(&handle, reading))
        }
        None => None,
    };
    let webview2 = bridge
        .launch
        .webview2_version
        .clone()
        .or_else(|| crate::webview2::ensure_webview2_runtime().ok());
    let windows = crate::webview2::windows_build();
    let state = bridge.state();
    let attach = view(&state);
    let runner = &state.attached.runner;
    let negotiated = &runner.negotiated;
    // A rejected runner is named only by its own handshake, never by the last attached one.
    let rejected = attach.incompatible.as_ref();
    let (runner_version, range, schema_version) = match rejected {
        Some(other) => (
            other.runner_version.as_deref(),
            other.runner_range,
            other.runner_schema_version,
        ),
        None => (
            Some(runner.service_version.as_str()),
            Some(runner.protocol_range),
            Some(runner.schema_version),
        ),
    };
    let unknown = || "unknown".to_string();
    let version = |value: Option<&str>| value.map_or("unknown", safe_version).to_string();
    let mut lines = vec![
        "Apollo Desktop diagnostics".to_string(),
        format!("desktop_version: {}", env!("CARGO_PKG_VERSION")),
        format!("runner_version: {}", version(runner_version)),
        format!(
            "protocol_range: {}",
            range.map_or_else(unknown, |range| format!(
                "{}.{}-{}.{}",
                range.major, range.min_minor, range.major, range.max_minor
            ))
        ),
        format!(
            "protocol_negotiated: {}",
            match rejected {
                Some(_) => unknown(),
                None => format!("{}.{}", negotiated.major, negotiated.minor),
            }
        ),
        format!(
            "schema_version: {}",
            schema_version.map_or_else(unknown, |version| version.to_string())
        ),
        format!("attach_state: {}", attach.state),
        format!(
            "attach_code: {}",
            attach.code.as_deref().map_or("none", safe_code)
        ),
        format!("generation: {}", state.attached.g),
        format!("profile_id: {}", state.attached.profile_id),
        format!(
            "instance_id: {}",
            match rejected {
                Some(_) => unknown(),
                None => state.attached.instance_id.to_string(),
            }
        ),
        format!("profile_root: {}", bridge.root_class.as_str()),
        format!(
            "runner_owned_by_desktop: {}",
            match rejected {
                Some(_) => unknown(),
                None => attach.runner_owned_by_desktop.to_string(),
            }
        ),
        format!("webview2_runtime: {}", version(webview2.as_deref())),
        format!("windows_build: {}", version(windows.as_deref())),
        // Warnings describe the last attached runner, never a rejected one.
        format!(
            "warnings: {}",
            match rejected {
                Some(_) => unknown(),
                None => attach
                    .warnings
                    .iter()
                    .map(|warning| safe_code(warning))
                    .collect::<Vec<_>>()
                    .join(", "),
            }
        ),
    ];
    match &local {
        Some(local) => lines.extend(local_lines(local)),
        None => lines.push("diagnostics_preference: unknown".to_string()),
    }
    if let Some(pid) = state.unconfirmed_pid {
        lines.push(format!("shutdown_unconfirmed_pid: {pid}"));
    }
    lines.push("recent_errors:".to_string());
    lines.extend(
        state
            .recent_errors
            .iter()
            .map(|(at, code)| format!("  {at} {}", safe_code(code))),
    );
    let text = lines.join("\n") + "\n";
    Ok(super::redact(&text, &state.attached.client.discovery()))
}

fn local_lines(local: &DiagnosticsView) -> Vec<String> {
    let preference = match local.reason {
        Some(reason) => format!("{} ({reason})", local.preference),
        None => local.preference.to_string(),
    };
    let files = |label: &str, files: &LogFiles| {
        format!(
            "{label}: {} files, {} bytes, last write {}",
            files.files,
            files.bytes,
            files.last_write.as_deref().unwrap_or("none")
        )
    };
    let mut lines = vec![
        format!("diagnostics_preference: {preference}"),
        format!("desktop_log_writer: {}", local.desktop_writer),
        format!("runner_log_writer: {}", local.runner_writer),
    ];
    match &local.logs {
        LogsObservation::Absent => lines.push("logs: absent".to_string()),
        LogsObservation::Unsafe => lines.push("logs: unsafe".to_string()),
        LogsObservation::Present { runner, desktop } => {
            lines.push(files("runner_logs", runner));
            lines.push(files("desktop_logs", desktop));
        }
    }
    lines
}
