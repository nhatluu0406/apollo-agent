//! Portable launch sequence L1–L5 (contract 2.3). L6/L7 are out of scope for D1.1b.1.

use std::path::{Path, PathBuf};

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
    /// Skip L2 when the host has no WebView2Loader (unit-only); production never sets this.
    pub skip_webview2_check: bool,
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
            let _version = crate::webview2::ensure_webview2_runtime()?;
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
        observation = wait_for_attach_after_spawn(&profile_root, &mut child).await?;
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

/// Convenience for the binary: launch, print AttachView JSON, detach runner, map exit code.
pub async fn run_launcher(data_dir: Option<&Path>) -> i32 {
    let options = LaunchOptions {
        data_dir: data_dir.map(Path::to_path_buf),
        ..LaunchOptions::default()
    };
    match launch(options).await {
        Ok(result) => {
            let attached = result.observation.state == AttachState::Attached;
            let view = result.detach_runner();
            match serde_json::to_string(&view) {
                Ok(json) => {
                    println!("{json}");
                    write_result_path(&json);
                }
                Err(err) => eprintln!("internal_error: {err}"),
            }
            if attached {
                0
            } else {
                exit_code_for_state(view.state.as_str(), view.code.as_deref())
            }
        }
        Err(err) => {
            let body = serde_json::json!({
                "error": {
                    "code": err.code(),
                    "message": err.message(),
                    "details": err.details(),
                }
            });
            let text = body.to_string();
            println!("{text}");
            write_result_path(&text);
            exit_code_for_error(err.code())
        }
    }
}

fn write_result_path(json: &str) {
    if let Ok(path) = std::env::var("APOLLO_DESKTOP_RESULT_PATH") {
        let _ = std::fs::write(path, json.as_bytes());
    }
}

fn exit_code_for_error(code: &str) -> i32 {
    match code {
        "invalid_request" => 2,
        "runner_missing" | "webview2_missing" | "runner_start_failed" => 3,
        c if c.starts_with("profile_") => 3,
        _ => 3,
    }
}

fn exit_code_for_state(state: &str, code: Option<&str>) -> i32 {
    match state {
        "attached" => 0,
        "incompatible" => 4,
        "profile_error" => 3,
        "stopped" | "stale" | "draining" | "disconnected" => 3,
        _ => exit_code_for_error(code.unwrap_or("runner_start_failed")),
    }
}
