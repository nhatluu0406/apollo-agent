//! L5 runner start (contract 2.6).

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_core::wire::ErrorEnvelopeOuter;

use crate::attach::{try_attach, AttachObservation};
use crate::error::{AttachState, LaunchError};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const STARTUP_DEADLINE: Duration = Duration::from_secs(15);

fn startup_deadline() -> Duration {
    if cfg!(debug_assertions) {
        if let Ok(raw) = std::env::var("APOLLO_DESKTOP_STARTUP_DEADLINE_MS") {
            if let Ok(ms) = raw.parse::<u64>() {
                return Duration::from_millis(ms.clamp(100, 15_000));
            }
        }
    }
    STARTUP_DEADLINE
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Child that does not kill the runner on drop (Desktop exit must leave it alive).
pub struct DetachedRunner {
    pub(crate) child: Option<Child>,
    pub pid: u32,
}

impl DetachedRunner {
    fn adopt(mut child: Child) -> Self {
        let pid = child.id();
        // Detach: do not kill on Drop. Close pipes after startup.
        let _ = child.stdin.take();
        let _ = child.stderr.take();
        Self {
            child: Some(child),
            pid,
        }
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match self.child.as_mut() {
            Some(child) => child.try_wait(),
            None => Ok(None),
        }
    }

    /// Release the process handle without terminating the runner (Windows: Drop closes handles only).
    pub fn detach(mut self) {
        release_child_handle(self.child.take());
    }
}

impl Drop for DetachedRunner {
    fn drop(&mut self) {
        release_child_handle(self.child.take());
    }
}

fn release_child_handle(child: Option<Child>) {
    if let Some(mut child) = child {
        let _ = child.stdin.take();
        let _ = child.stdout.take();
        let _ = child.stderr.take();
        // Dropping `Child` on Windows closes the process handle without terminating.
    }
}

#[derive(Debug, Default)]
pub struct SpawnOutcome {
    pub warnings: Vec<&'static str>,
    pub runner_owned_by_desktop: bool,
}

/// Spawn `apollo-runner.exe --data-dir <root> serve` with the contract creation flags.
pub fn spawn_runner(
    runner: &Path,
    root: &Path,
) -> Result<(DetachedRunner, SpawnOutcome), LaunchError> {
    let mut outcome = SpawnOutcome {
        runner_owned_by_desktop: true,
        ..SpawnOutcome::default()
    };

    let mut child = match spawn_with_flags(runner, root, true) {
        Ok(child) => child,
        Err(err) if is_access_denied(&err) => {
            let child = spawn_with_flags(runner, root, false).map_err(|e| {
                LaunchError::typed(
                    "runner_start_failed",
                    format!("failed to start runner: {e}"),
                )
            })?;
            outcome.warnings.push("runner_job_bound");
            child
        }
        Err(err) => {
            return Err(LaunchError::typed(
                "runner_start_failed",
                format!("failed to start runner: {err}"),
            ));
        }
    };

    // Keep stdout as the startup channel; stderr/stdin are null.
    let _ = child.stderr.take();
    Ok((DetachedRunner::adopt(child), outcome))
}

fn spawn_with_flags(runner: &Path, root: &Path, breakaway: bool) -> std::io::Result<Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        if breakaway {
            flags |= CREATE_BREAKAWAY_FROM_JOB;
        }
        Command::new(runner)
            .arg("--data-dir")
            .arg(root)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    }
    #[cfg(not(windows))]
    {
        let _ = breakaway;
        Command::new(runner)
            .arg("--data-dir")
            .arg(root)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    }
}

fn is_access_denied(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(5) // ERROR_ACCESS_DENIED
}

/// Poll discovery/attach for up to 15s after spawn (2.6 steps 2–5).
pub async fn wait_for_attach_after_spawn(
    root: &Path,
    runner: &mut DetachedRunner,
    deadline_override: Option<Duration>,
) -> Result<AttachObservation, LaunchError> {
    let deadline = Instant::now() + deadline_override.unwrap_or_else(startup_deadline);
    let mut saw_profile_locked = false;
    let mut child_exit_code: Option<String> = None;
    let mut child_exit_message = String::new();
    let mut child_exit_handled = false;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        // Prefer attach whenever discovery names a live instance.
        // Bound each attempt so a slow TLS handshake cannot stall past the deadline.
        let attach_budget = remaining.min(Duration::from_secs(2));
        let obs = match tokio::time::timeout(attach_budget, try_attach(root)).await {
            Ok(obs) => obs,
            Err(_) => AttachObservation {
                rejected: None,
                state: AttachState::Stale,
                generation: None,
                code: Some("transport_interrupted".into()),
                message: "attach attempt timed out".into(),
            },
        };
        if obs.state == AttachState::Attached {
            // Close the startup pipe; leave the process running.
            if let Some(child) = runner.child.as_mut() {
                let _ = child.stdout.take();
            }
            return Ok(obs);
        }

        if !child_exit_handled {
            match runner.try_wait() {
                Ok(Some(_status)) => {
                    child_exit_handled = true;
                    let envelope = read_child_stdout(runner);
                    let (code, message) = envelope.unwrap_or_else(|| {
                        (
                            "runner_start_failed".into(),
                            "runner exited before becoming ready".into(),
                        )
                    });
                    if code == "profile_locked" {
                        saw_profile_locked = true;
                        child_exit_code = Some(code);
                        child_exit_message = message;
                        // Drop the exited child handle; keep polling discovery until deadline.
                        runner.child = None;
                    } else {
                        return Ok(map_child_exit_to_attach(&code, &message));
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    return Err(LaunchError::typed(
                        "runner_start_failed",
                        format!("failed to poll runner: {err}"),
                    ));
                }
            }
        }

        if Instant::now() >= deadline {
            break;
        }

        let sleep_for = POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
        if !sleep_for.is_zero() {
            tokio::time::sleep(sleep_for).await;
        }
    }

    if saw_profile_locked {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            let obs = match tokio::time::timeout(remaining, try_attach(root)).await {
                Ok(obs) => obs,
                Err(_) => AttachObservation {
                    rejected: None,
                    state: AttachState::Stale,
                    generation: None,
                    code: Some("transport_interrupted".into()),
                    message: "attach attempt timed out".into(),
                },
            };
            if obs.state == AttachState::Attached {
                return Ok(obs);
            }
        }
        return Ok(AttachObservation {
            rejected: None,
            state: AttachState::ProfileError,
            generation: None,
            code: child_exit_code.or_else(|| Some("profile_locked".into())),
            message: if child_exit_message.is_empty() {
                "Another Apollo runner holds this data folder.".into()
            } else {
                child_exit_message
            },
        });
    }
    Ok(AttachObservation {
        rejected: None,
        state: AttachState::Disconnected,
        generation: None,
        code: Some("runner_start_failed".into()),
        message: "The runner has not started yet".into(),
    })
}

fn read_child_stdout(runner: &mut DetachedRunner) -> Option<(String, String)> {
    let child = runner.child.as_mut()?;
    let mut stdout = child.stdout.take()?;
    let mut buf = String::new();
    let _ = stdout.read_to_string(&mut buf);
    let line = buf.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    let envelope: ErrorEnvelopeOuter = serde_json::from_str(line).ok()?;
    Some((envelope.error.code, envelope.error.message))
}

fn map_child_exit_to_attach(code: &str, message: &str) -> AttachObservation {
    match code {
        "profile_locked" => AttachObservation {
            rejected: None,
            state: AttachState::ProfileError,
            generation: None,
            code: Some(code.into()),
            message: "Another Apollo runner holds this data folder.".into(),
        },
        "protocol_major_incompatible" | "protocol_minor_unsupported" => AttachObservation {
            rejected: None,
            state: AttachState::Incompatible,
            generation: None,
            code: Some(code.into()),
            message: message.into(),
        },
        "profile_mismatch"
        | "profile_acl_unsafe"
        | "profile_path_reparse_point"
        | "profile_owner_mismatch"
        | "profile_identity_missing"
        | "profile_path_missing" => AttachObservation {
            rejected: None,
            state: AttachState::ProfileError,
            generation: None,
            code: Some(code.into()),
            message: message.into(),
        },
        _ => AttachObservation {
            rejected: None,
            state: AttachState::Disconnected,
            generation: None,
            code: Some(code.into()),
            message: message.into(),
        },
    }
}
