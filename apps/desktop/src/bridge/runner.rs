//! Stop runner and Start (contract 2.6 and 3.3).
//!
//! Stop opens the runner process before it sends one shutdown request to the attached instance, and
//! never sends it again. An unanswered request is resolved by observing the profile. The Desktop
//! never terminates a runner, and Start runs only on the owner's request.

use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::{ApiClient, ShutdownTransportPin};
use apollo_client::process::{
    open_process_for_shutdown, verify_shutdown_ack, wait_process_exit, ProcessHandle,
    ShutdownAttachment, WaitOutcome,
};
use apollo_core::wire::ServiceState;
use serde::{Deserialize, Serialize};
use tauri::ipc::Request;
use tauri::{Manager, State, WebviewWindow};
use uuid::Uuid;

use super::live::view;
use super::{accept, Attached, Bridge, BridgeError, Disposition, Link, NoArgs};
use crate::attach::{try_attach, AttachGeneration, AttachObservation, AttachView};
use crate::error::{AttachState, LaunchError};
use crate::spawn::{spawn_runner, wait_for_attach_after_spawn};

pub(super) const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// Pause between observations of a profile whose Stop went unanswered.
const OBSERVE_INTERVAL: Duration = Duration::from_millis(250);
/// One attach attempt while Stop is resolved, so a slow handshake cannot hold the wait.
const ATTACH_BUDGET: Duration = Duration::from_secs(5);
/// Each wait of the background exit watch, so the watch ends with the app.
const EXIT_POLL: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StopArgs {
    instance_id: Uuid,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StopOutcome {
    /// The runner exited. `attach` shows what the profile holds now.
    Stopped,
    /// The runner acknowledged or is draining and has not exited. Start stays disabled.
    Unconfirmed,
    /// The same instance still serves. Only an explicit repeat stops it.
    NotConfirmed,
    /// Discovery names a newer instance. It is attached and was not stopped.
    Replaced,
    /// No observation settled the request before the wait ended.
    Unresolved,
}

#[derive(Debug, Serialize)]
pub(super) struct RunnerStopResult {
    outcome: StopOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_status: Option<u32>,
    attach: AttachView,
}

/// A mutation while Stop runner is in progress. Nothing was sent.
pub(super) fn stopping() -> BridgeError {
    BridgeError::rejected("service_draining", "The Apollo runner is stopping.")
}

/// The open handle of the runner that Stop targets. A matching acknowledgement, or a status read
/// of the same instance after it opened, confirms that it refers to that runner.
struct Target {
    attached: Attached,
    pin: ShutdownTransportPin,
    process: Arc<ProcessHandle>,
}

#[tauri::command]
pub(super) async fn runner_stop(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<RunnerStopResult, BridgeError> {
    let StopArgs { instance_id } = accept(&window, &request)?;
    let _one = bridge.reattach.lock().await;
    let target = bridge.begin_stop(instance_id)?;
    bridge.pause_watches();
    bridge.wake.notify_one();
    let (outcome, exit_status) = match send_stop(&bridge, &target).await {
        Ok(stopped) => stopped,
        Err(error) => {
            bridge.end_stop(target.attached.g);
            return Err(error);
        }
    };
    let attach = view(&bridge.state());
    Ok(RunnerStopResult {
        outcome,
        exit_status,
        attach,
    })
}

#[tauri::command]
pub(super) async fn runner_start(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<AttachView, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let _one = bridge.reattach.lock().await;
    let root = {
        let state = bridge.state();
        if let Some(process) = &state.pending_exit {
            if matches!(
                wait_process_exit(process, Duration::ZERO),
                Ok(WaitOutcome::TimedOut)
            ) {
                let message = "The runner has not stopped yet.";
                return Err(BridgeError::rejected("shutdown_unconfirmed", message));
            }
        }
        if state.stop_unresolved {
            let message = "The runner stop did not finish. Reconnect or try again.";
            return Err(BridgeError::rejected("shutdown_unconfirmed", message));
        }
        let startable = matches!(
            state.link,
            Link::Lost {
                state: AttachState::Stopped | AttachState::Stale,
                ..
            }
        );
        if !startable {
            let message = "Start is available only when the runner is stopped.";
            return Err(BridgeError::rejected("invalid_request", message));
        }
        state.attached.profile_root.clone()
    };
    let Some(runner) = bridge.runner.clone() else {
        return Err(start_failed(&LaunchError::typed("runner_missing", "")));
    };
    let (mut child, spawned) = spawn_runner(&runner, &root).map_err(|err| start_failed(&err))?;
    let pid = child.pid;
    let observed = wait_for_attach_after_spawn(&root, &mut child, None).await;
    // The runner outlives this window whatever the attach found.
    child.detach();
    let observation = observed.map_err(|err| start_failed(&err))?;
    {
        let mut state = bridge.state();
        for warning in spawned.warnings {
            if !state.warnings.contains(&warning) {
                state.warnings.push(warning);
            }
        }
    }
    match observation.generation {
        Some(generation) => {
            let owned = generation.runner_pid == pid;
            bridge.adopt(generation, owned);
        }
        None => bridge.settle_lost(&observation),
    }
    let state = bridge.state();
    Ok(view(&state))
}

fn start_failed(err: &LaunchError) -> BridgeError {
    let message = match err.code() {
        "runner_missing" => "The Apollo runner is missing from this folder.",
        _ => "The Apollo runner could not start.",
    };
    BridgeError {
        disposition: Disposition::Unavailable,
        ..BridgeError::rejected(err.code(), message)
    }
}

/// Send the one request and settle its outcome. An error means nothing changed.
async fn send_stop(
    bridge: &Bridge,
    target: &Target,
) -> Result<(StopOutcome, Option<u32>), BridgeError> {
    let client = &target.attached.client;
    let sent = client.shutdown_on_pinned_transport(&target.pin).await;
    let attachment = ShutdownAttachment {
        profile_id: target.pin.profile_id,
        instance_id: target.pin.instance_id,
        pid: target.pin.pid,
    };
    match sent {
        Ok(ack) if verify_shutdown_ack(&attachment, &ack).is_ok() => {
            // The runner answered after the handle opened, so the handle is that runner.
            Ok(wait_for_exit(bridge, target, bridge.stop_timeout).await)
        }
        Ok(_) => {
            bridge.record_error("instance_mismatch");
            Ok(resolve(bridge, target).await)
        }
        Err(err) => {
            let error = BridgeError::from_mutation(&err, &client.discovery());
            bridge.record_error(&error.code);
            if error.disposition == Disposition::Rejected {
                return Err(error);
            }
            Ok(resolve(bridge, target).await)
        }
    }
}

/// Wait on a confirmed handle. On exit, observe the profile; otherwise keep Start disabled until
/// the process ends.
async fn wait_for_exit(
    bridge: &Bridge,
    target: &Target,
    timeout: Duration,
) -> (StopOutcome, Option<u32>) {
    match wait_off_thread(&target.process, timeout).await {
        Some(WaitOutcome::Exited { code }) => {
            if code != 0 {
                bridge.record_error("shutdown_failed");
            }
            {
                let mut state = bridge.state();
                state.stop_unresolved = false;
                state.pending_exit = None;
                state.unconfirmed_pid = None;
            }
            settle(bridge, target.attached.g).await;
            (StopOutcome::Stopped, Some(code))
        }
        Some(WaitOutcome::TimedOut) | None => {
            bridge.unconfirmed(target);
            (StopOutcome::Unconfirmed, None)
        }
    }
}

/// Contract 3.3 step 4: no acknowledgement. Observe until the outcome is known, never resend.
async fn resolve(bridge: &Bridge, target: &Target) -> (StopOutcome, Option<u32>) {
    let attached = &target.attached;
    let root = &attached.profile_root;
    let deadline = Instant::now() + bridge.stop_timeout;
    loop {
        if Instant::now() >= deadline {
            bridge.settle_unresolved(target, None);
            return (StopOutcome::Unresolved, None);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());

        if let Ok(Ok(status)) = tokio::time::timeout(
            remaining,
            ApiClient::status_on_pinned_transport(&target.pin),
        )
        .await
        {
            if status.data.state == ServiceState::Draining {
                let left = deadline.saturating_duration_since(Instant::now());
                return wait_for_exit(bridge, target, left).await;
            }
        }

        if Instant::now() >= deadline {
            bridge.settle_unresolved(target, None);
            return (StopOutcome::Unresolved, None);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let budget = remaining.min(ATTACH_BUDGET);
        let observation = observe(root, budget).await;
        match observation.state {
            AttachState::Attached => {
                let generation = observation.generation.expect("attached generation");
                let same = generation.instance_id == attached.instance_id;
                let owned = same && bridge.state().runner_owned_by_desktop;
                bridge.adopt(generation, owned);
                let outcome = if same {
                    StopOutcome::NotConfirmed
                } else {
                    StopOutcome::Replaced
                };
                return (outcome, None);
            }
            AttachState::Draining
            | AttachState::Stopped
            | AttachState::Stale
            | AttachState::Stopping
            | AttachState::Disconnected => {}
            AttachState::Incompatible | AttachState::ProfileError => {
                bridge.settle_unresolved(target, Some(&observation));
                return (StopOutcome::Unresolved, None);
            }
        }

        let pause = OBSERVE_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
    }
}

async fn observe(root: &std::path::Path, budget: Duration) -> AttachObservation {
    match tokio::time::timeout(budget, try_attach(root)).await {
        Ok(observation) => observation,
        Err(_) => AttachObservation {
            rejected: None,
            state: AttachState::Stale,
            generation: None,
            code: Some("transport_interrupted".into()),
            message: String::new(),
        },
    }
}

/// `None` when the wait itself failed.
async fn wait_off_thread(process: &Arc<ProcessHandle>, timeout: Duration) -> Option<WaitOutcome> {
    let process = process.clone();
    let waited =
        tauri::async_runtime::spawn_blocking(move || wait_process_exit(&process, timeout)).await;
    waited.ok().and_then(Result::ok)
}

/// Observe the profile after the target exited and show what it holds. A newer runner is attached.
async fn settle(bridge: &Bridge, g: u64) {
    let root = {
        let state = bridge.state();
        if state.attached.g != g {
            return;
        }
        state.attached.profile_root.clone()
    };
    let observation = observe(&root, ATTACH_BUDGET).await;
    match observation.generation {
        Some(generation) => bridge.adopt(generation, false),
        None => bridge.settle_positive_stop(&observation),
    }
}

impl Bridge {
    /// Check the request, open the target process, then enter `stopping`. Nothing is sent yet.
    fn begin_stop(&self, instance_id: Uuid) -> Result<Target, BridgeError> {
        let (attached, pin) = {
            let state = self.state();
            match state.link {
                Link::Attached => {}
                Link::Stopping => return Err(stopping()),
                Link::Lost { .. } => {
                    return Err(BridgeError {
                        disposition: Disposition::Unavailable,
                        ..BridgeError::rejected(
                            "service_unavailable",
                            "The Apollo runner is not available.",
                        )
                    })
                }
            }
            let attached = state.attached.clone();
            if attached.runner.features.get("shutdown") != Some(&true) {
                let message = "This Apollo runner cannot be stopped from the Desktop.";
                return Err(BridgeError::rejected("capability_unavailable", message));
            }
            let pin = attached.client.pin_shutdown_transport();
            if instance_id != attached.instance_id || pin.instance_id != attached.instance_id {
                let message = "The runner changed. Reconnect before stopping it.";
                return Err(BridgeError::rejected("instance_mismatch", message));
            }
            (attached, pin)
        };
        let process = open_process_for_shutdown(pin.pid).map_err(|err| {
            let error = BridgeError::from_client(&err, &attached.client.discovery());
            self.observe(&attached, Some(&error));
            error
        })?;
        let mut state = self.state();
        if state.attached.g != attached.g || !matches!(state.link, Link::Attached) {
            return Err(stopping());
        }
        state.link = Link::Stopping;
        state.poll.pause();
        state.attach_changed = true;
        Ok(Target {
            attached,
            pin,
            process: Arc::new(process),
        })
    }

    /// Nothing was stopped: serve generation `g` again.
    fn end_stop(&self, g: u64) {
        let mut state = self.state();
        if state.attached.g == g && matches!(state.link, Link::Stopping) {
            state.link = Link::Attached;
            state.poll.new_generation(g);
            state.attach_changed = true;
        }
        drop(state);
        self.wake.notify_one();
    }

    /// Serve a generation found while stopping or starting.
    fn adopt(&self, generation: AttachGeneration, owned: bool) {
        self.state().runner_owned_by_desktop = owned;
        self.attach(generation);
    }

    /// Stop settled with positive exit evidence (contract 3.3 step 4).
    fn settle_positive_stop(&self, observation: &AttachObservation) {
        let mut state = self.state();
        state.stop_unresolved = false;
        drop(state);
        self.settle_lost(observation);
    }

    fn settle_unresolved(&self, target: &Target, observation: Option<&AttachObservation>) {
        let mut state = self.state();
        if matches!(
            wait_process_exit(&target.process, Duration::ZERO),
            Ok(WaitOutcome::TimedOut)
        ) {
            state.pending_exit = Some(target.process.clone());
        }
        state.stop_unresolved = true;
        drop(state);
        let lost = match observation {
            Some(obs) => AttachObservation {
                rejected: None,
                state: obs.state,
                generation: None,
                code: Some("shutdown_unconfirmed".into()),
                message: obs.message.clone(),
            },
            None => AttachObservation {
                rejected: None,
                state: AttachState::Disconnected,
                generation: None,
                code: Some("shutdown_unconfirmed".into()),
                message: String::new(),
            },
        };
        self.settle_lost(&lost);
        if let Some(obs) = observation {
            if let Some(code) = &obs.code {
                self.record_error(code);
            }
        }
        let process = target.process.clone();
        let Some(app) = self.app.get().cloned() else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            loop {
                match wait_off_thread(&process, EXIT_POLL).await {
                    Some(WaitOutcome::Exited { .. }) => break,
                    Some(WaitOutcome::TimedOut) => {}
                    None => return,
                }
            }
            let bridge = app.state::<Bridge>();
            let mut state = bridge.state();
            if state
                .pending_exit
                .as_ref()
                .is_some_and(|pending| Arc::ptr_eq(pending, &process))
            {
                state.pending_exit = None;
            }
        });
    }
    /// Show an observation without a generation and keep automatic work paused.
    fn settle_lost(&self, observation: &AttachObservation) {
        let mut state = self.state();
        state.link = Link::Lost {
            state: observation.state,
            code: observation.code.clone(),
            rejected: observation.rejected.clone(),
        };
        state.poll.pause();
        state.discovery_checked = None;
        state.attach_changed = true;
        drop(state);
        if let Some(code) = &observation.code {
            self.record_error(code);
        }
        self.wake.notify_one();
    }

    /// Acknowledged or draining, still running when the wait ended. Start stays disabled until the
    /// process ends, then the profile is observed again.
    fn unconfirmed(&self, target: &Target) {
        let g = target.attached.g;
        let process = target.process.clone();
        {
            let mut state = self.state();
            state.unconfirmed_pid = Some(target.pin.pid);
            state.pending_exit = Some(process.clone());
        }
        self.settle_lost(&AttachObservation {
            rejected: None,
            state: AttachState::Draining,
            generation: None,
            code: Some("shutdown_unconfirmed".into()),
            message: String::new(),
        });
        let Some(app) = self.app.get().cloned() else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            loop {
                match wait_off_thread(&process, EXIT_POLL).await {
                    Some(WaitOutcome::Exited { .. }) => break,
                    Some(WaitOutcome::TimedOut) => {}
                    None => return,
                }
            }
            let bridge = app.state::<Bridge>();
            let _one = bridge.reattach.lock().await;
            let waiting = {
                let mut state = bridge.state();
                if state
                    .pending_exit
                    .as_ref()
                    .is_some_and(|pending| Arc::ptr_eq(pending, &process))
                {
                    state.pending_exit = None;
                    state.unconfirmed_pid = None;
                }
                matches!(state.link, Link::Lost { .. })
            };
            if waiting {
                settle(&bridge, g).await;
            }
        });
    }
}
