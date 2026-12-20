//! Portable launch sequence L1–L5 (contract 2.3). The binary continues with L6 and L7.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use crate::attach::{try_attach, AttachObservation, AttachView};
use crate::error::{AttachState, LaunchError};
use crate::paths::{resolve_profile_root, validate_root_if_present, BundlePaths};
use crate::spawn::{spawn_runner, wait_for_attach_after_spawn, DetachedRunner};

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Optional absolute `--data-dir` override (dev builds).
    pub data_dir: Option<PathBuf>,
    /// When set, resolve the bundle as if this were the launcher image (tests).
    pub launcher_exe: Option<PathBuf>,
    /// Skip L2 for launcher-only tests; production never sets this.
    pub skip_webview2_check: bool,
    /// Caps the L5 startup attach poll (tests and `APOLLO_DESKTOP_STARTUP_DEADLINE_MS` otherwise).
    #[doc(hidden)]
    pub startup_deadline: Option<Duration>,
}

/// Result of L1–L5. On `Attached`, `runner` is present only when this launch spawned it.
pub struct LaunchResult {
    pub observation: AttachObservation,
    pub profile_root: PathBuf,
    pub bundle: BundlePaths,
    pub warnings: Vec<&'static str>,
    pub runner_owned_by_desktop: bool,
    pub runner: Option<DetachedRunner>,
}

impl LaunchResult {
    pub fn view(&self) -> AttachView {
        self.observation.to_view(
            &self.profile_root,
            self.runner_owned_by_desktop,
            &self.warnings,
        )
    }

    /// The typed failure when L5 ended without an attached runner.
    pub fn failure(&self) -> Option<LaunchError> {
        let observation = &self.observation;
        if observation.state == AttachState::Attached {
            return None;
        }
        let fallback = match observation.state {
            AttachState::Draining => "service_draining",
            _ => "runner_start_failed",
        };
        Some(LaunchError::typed_with_details(
            observation.code.as_deref().unwrap_or(fallback),
            observation.message.clone(),
            json!({
                "state": observation.state.as_str(),
                "profile_root": self.profile_root.display().to_string(),
                "warnings": self.warnings,
            }),
        ))
    }

    /// Detach any owned runner so Drop of this result cannot affect it.
    pub fn detach_runner(mut self) -> AttachView {
        if let Some(runner) = self.runner.take() {
            runner.detach();
        }
        self.view()
    }
}

/// Run L1–L5. Spawns at most one runner per call.
pub async fn launch(options: LaunchOptions) -> Result<LaunchResult, LaunchError> {
    // L1
    let bundle = match options.launcher_exe.as_deref() {
        Some(exe) => BundlePaths::resolve_from_exe(exe)?,
        None => BundlePaths::resolve()?,
    };
    let profile_root = resolve_profile_root(&bundle, options.data_dir.as_deref())?;

    // L2
    if !options.skip_webview2_check {
        #[cfg(windows)]
        {
            // Before any spawn or write, so a rejected launch leaves nothing behind. Also before the
            // runtime lookup, which the same overrides can redirect.
            crate::webview2::reject_overrides(&profile_root.join("webview"))?;
            crate::webview2::ensure_webview2_runtime()?;
        }
        #[cfg(not(windows))]
        {
            return Err(LaunchError::typed(
                "webview2_missing",
                "WebView2 Runtime check requires Windows",
            ));
        }
    }

    // L3
    validate_root_if_present(&profile_root)?;
    #[cfg(windows)]
    crate::profile::ensure_desktop_unlocked(&profile_root)?;

    // L4
    let mut observation = try_attach(&profile_root).await;
    let mut warnings: Vec<&'static str> = Vec::new();
    let mut runner_owned = false;
    let mut runner = None;

    let needs_start = matches!(observation.state, AttachState::Stopped | AttachState::Stale);

    if needs_start {
        // L5 — at most once
        let (mut child, spawn_outcome) = spawn_runner(&bundle.runner, &profile_root)?;
        warnings.extend(spawn_outcome.warnings.iter().copied());
        let spawned_pid = child.pid;
        observation =
            wait_for_attach_after_spawn(&profile_root, &mut child, options.startup_deadline)
                .await?;
        if observation.state == AttachState::Attached {
            runner_owned = observation
                .generation
                .as_ref()
                .is_some_and(|gen| gen.runner_pid == spawned_pid);
            if runner_owned {
                runner = Some(child);
            } else {
                child.detach();
            }
        } else {
            runner_owned = false;
            // Child may have exited (profile_locked path keeps polling without a live child).
            child.detach();
        }
    }

    Ok(LaunchResult {
        observation,
        profile_root,
        bundle,
        warnings,
        runner_owned_by_desktop: runner_owned,
        runner,
    })
}

/// Process exit code for a typed launch failure.
pub fn exit_code_for_error(code: &str) -> i32 {
    match code {
        "invalid_request" => 2,
        "protocol_major_incompatible"
        | "protocol_minor_unsupported"
        | "schema_version_unsupported" => 4,
        _ => 3,
    }
}
