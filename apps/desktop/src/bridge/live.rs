//! The live engine: attach generations, summary polling and native visibility (contract 4.5, 4.7).
//!
//! Every generation has its own `ApiClient`, so each one gets the client's single rediscovery. Once
//! a generation stops answering, automatic work waits until discovery names another instance, the
//! window gains focus, or the owner asks to reconnect. Nothing here sends a mutation.

use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_client::profile::read_discovery;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::ipc::Request;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, Wry};

use super::{accept, Attached, Bridge, BridgeError, BridgeState, Link, NoArgs};
use crate::attach::{try_attach, AttachView};
use crate::error::AttachState;
use crate::poll::{Failure, Query, Surface};
use crate::shell::MAIN_WINDOW;

pub(super) const ATTACH_EVENT: &str = "apollo://attach";
pub(super) const SUMMARIES_EVENT: &str = "apollo://summaries";
/// How often a disconnected, visible window reads discovery.
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(2);
const MAX_SURFACES: usize = 8;

/// Start the engine for the managed bridge of `app`. It runs until the process ends.
pub(crate) fn start(app: &AppHandle<Wry>) {
    let bridge = app.state::<Bridge>();
    if bridge.app.set(app.clone()).is_ok() {
        tauri::async_runtime::spawn(engine(app.clone()));
    }
}

async fn engine(app: AppHandle<Wry>) {
    let bridge = app.state::<Bridge>();
    loop {
        let notified = bridge.wake.notified();
        match step(&app, &bridge) {
            Some(at) => {
                let at = tokio::time::Instant::from_std(at);
                tokio::select! {
                    () = notified => {}
                    () = tokio::time::sleep_until(at) => {}
                }
            }
            None => notified.await,
        }
    }
}

/// Start whatever is due and return when to look again.
fn step(app: &AppHandle<Wry>, bridge: &Bridge) -> Option<Instant> {
    let now = Instant::now();
    let mut state = bridge.state();
    if std::mem::take(&mut state.attach_changed) {
        bridge.emit(ATTACH_EVENT, view(&state));
    }
    let mut reattach = std::mem::take(&mut state.reattach_wanted);
    let attached = state.attached.clone();
    for query in state.poll.start(now) {
        tauri::async_runtime::spawn(fetch(app.clone(), query, attached.clone()));
    }
    let live = matches!(state.link, Link::Attached);
    if live {
        for (run_id, after) in state.watches.claim_pending(attached.g) {
            let client = attached.client.clone();
            let task = super::watch::follow(app.clone(), run_id, attached.g, client, after);
            let task = tauri::async_runtime::spawn(task);
            state.watches.set_task(run_id, attached.g, task);
        }
    }
    let mut wake_at = state.poll.next_wake(now);
    let mut check = false;
    let stopping = matches!(state.link, Link::Stopping);
    if !live && !stopping && state.poll.shown() {
        let due = state
            .discovery_checked
            .map_or(now, |at| at + DISCOVERY_INTERVAL);
        let next = if due <= now {
            state.discovery_checked = Some(now);
            check = true;
            now + DISCOVERY_INTERVAL
        } else {
            due
        };
        wake_at = Some(wake_at.map_or(next, |at| at.min(next)));
    }
    drop(state);
    // The file only, with the client's ACL checks. No request.
    if check {
        if let Ok(discovery) = read_discovery(&attached.profile_root) {
            let mut state = bridge.state();
            if discovery.instance_id != state.seen_instance {
                state.seen_instance = discovery.instance_id;
                reattach = true;
            }
        }
    }
    if reattach {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { reattach_now(&app.state::<Bridge>()).await });
    }
    wake_at
}

/// Attach the profile root again with a new client, unless the current generation still serves
/// the instance that discovery names.
async fn reattach_now(bridge: &Bridge) {
    if bridge.stopping() {
        return;
    }
    let _one = bridge.reattach.lock().await;
    let (attached, live) = {
        let state = bridge.state();
        if matches!(state.link, Link::Stopping) {
            return;
        }
        (state.attached.clone(), matches!(state.link, Link::Attached))
    };
    let root = &attached.profile_root;
    let unchanged = |instance| instance == attached.instance_id;
    let current = read_discovery(root).is_ok_and(|d| unchanged(d.instance_id))
        && unchanged(attached.client.discovery().instance_id);
    if live && current {
        return;
    }
    let stop_unresolved = bridge.state().stop_unresolved;
    let observation = try_attach(root).await;
    match observation.generation {
        Some(generation) => bridge.attach(generation),
        None => {
            if stop_unresolved {
                return;
            }
            let code = observation.code.clone();
            {
                let mut state = bridge.state();
                state.link = Link::Lost {
                    state: observation.state,
                    code: code.clone(),
                };
                state.poll.pause();
                state.attach_changed = true;
            }
            if let Some(code) = code {
                bridge.record_error(&code);
            }
            bridge.wake.notify_one();
        }
    }
}

/// One first-page summary request on the generation of `attached`.
async fn fetch(app: AppHandle<Wry>, query: Query, attached: Attached) {
    let client: &ApiClient = &attached.client;
    let result = client.list_run_summaries(query.query_string()).await;
    let bridge = app.state::<Bridge>();
    let outcome = match result {
        Ok(envelope) => {
            bridge.observe(&attached, None);
            serde_json::to_value(envelope.data).map_err(|_| Failure::Other)
        }
        Err(err) => {
            let error = BridgeError::from_client(&err, &client.discovery());
            bridge.observe(&attached, Some(&error));
            Err(match error.disposition {
                super::Disposition::Unavailable => Failure::Attach,
                _ => Failure::Other,
            })
        }
    };
    let drifted = attached.client.discovery().instance_id != attached.instance_id;
    {
        let mut state = bridge.state();
        let stopping = matches!(state.link, Link::Stopping);
        if drifted || stopping || attached.g != state.attached.g {
            state.poll.abandon_in_flight(query, attached.g);
            drop(state);
            bridge.wake.notify_one();
            return;
        }
        let changed = state
            .poll
            .complete(Instant::now(), query, attached.g, outcome);
        if let Some(page) = changed {
            let mut payload = json!({ "g": attached.g, "query": query.name(), "data": page });
            if query == Query::Inbox {
                let count = payload["data"]["items"].as_array().map_or(0, Vec::len);
                let partial = !payload["data"]["next_cursor"].is_null();
                payload["count"] = json!(count);
                payload["partial"] = json!(partial);
            }
            bridge.emit(SUMMARIES_EVENT, payload);
        }
    }
    bridge.wake.notify_one();
}

impl Bridge {
    /// Send an event to the main window. Callers may hold the bridge lock: emitting only queues a
    /// script for the window and never waits for the event loop.
    pub(super) fn emit(&self, event: &str, payload: impl Serialize + Clone) {
        if let Some(app) = self.app.get() {
            let _ = app.emit_to(MAIN_WINDOW, event, payload);
        }
    }

    /// Native focus of the main window.
    pub(crate) fn window_focused(&self, focused: bool) {
        let mut state = self.state();
        let gained = focused && !state.poll.focused();
        state.poll.set_focused(focused);
        let settled = matches!(state.link, Link::Lost { .. });
        if gained && state.poll.shown() && settled {
            state.reattach_wanted = true;
        }
        drop(state);
        self.wake.notify_one();
    }

    /// Native minimize and restore of the main window.
    pub(crate) fn window_minimized(&self, minimized: bool) {
        let mut state = self.state();
        let was_shown = state.poll.shown();
        state.poll.set_minimized(minimized);
        if !was_shown && state.poll.shown() {
            state.discovery_checked = None;
        }
        drop(state);
        self.wake.notify_one();
    }

    fn stopping(&self) -> bool {
        matches!(self.state().link, Link::Stopping)
    }
}

/// The attach state of the latest generation. It names no bearer, CA, discovery path, port or PID.
pub(super) fn view(state: &BridgeState) -> AttachView {
    let attached = &state.attached;
    let runner = &attached.runner;
    let (attach_state, code) = match &state.link {
        Link::Attached => (AttachState::Attached, None),
        Link::Stopping => (AttachState::Stopping, None),
        Link::Lost { state, code } => (*state, code.clone()),
    };
    AttachView {
        state: attach_state.as_str().to_string(),
        g: Some(attached.g),
        profile_root_display: display_path(&attached.profile_root.display().to_string()),
        profile_id: Some(attached.profile_id),
        instance_id: Some(attached.instance_id),
        service_version: Some(runner.service_version.clone()),
        schema_version: Some(runner.schema_version),
        protocol_range: Some(runner.protocol_range),
        negotiated: Some(runner.negotiated),
        features: Some(runner.features.clone()),
        runner_owned_by_desktop: state.runner_owned_by_desktop,
        warnings: state.warnings.clone(),
        code,
        message: None,
    }
}

fn display_path(path: &str) -> String {
    match std::env::var("USERPROFILE") {
        Ok(home) if !home.is_empty() => path.replace(&home, "%USERPROFILE%"),
        _ => path.to_string(),
    }
}

#[tauri::command]
pub(super) async fn attach_get(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<AttachView, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let state = bridge.state();
    Ok(view(&state))
}

/// Reconnect: a new generation unless the current one still serves the discovered instance.
#[tauri::command]
pub(super) async fn attach_retry(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<AttachView, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    reattach_now(&bridge).await;
    let state = bridge.state();
    Ok(view(&state))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SurfacesArgs {
    surfaces: Vec<Surface>,
    /// `document.visibilityState === 'visible'`.
    visible: bool,
    /// Explicit Refresh of every visible surface.
    #[serde(default)]
    refresh: bool,
}

#[tauri::command]
pub(super) async fn surfaces_set(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<(), BridgeError> {
    let args: SurfacesArgs = accept(&window, &request)?;
    if args.surfaces.len() > MAX_SURFACES {
        let message = format!("surfaces must list at most {MAX_SURFACES} entries");
        return Err(BridgeError::rejected("invalid_request", message));
    }
    {
        let mut state = bridge.state();
        let was_shown = state.poll.shown();
        state
            .poll
            .set_surfaces(&args.surfaces, args.visible, args.refresh);
        if !was_shown && state.poll.shown() {
            state.discovery_checked = None;
        }
    }
    bridge.wake.notify_one();
    Ok(())
}

/// Versions, identifiers and error codes for a support request. No secret, path below the
/// account folder, goal, key or content.
#[tauri::command]
pub(super) async fn diagnostics_copy(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<String, BridgeError> {
    let NoArgs {} = accept(&window, &request)?;
    let webview2 = bridge
        .launch
        .webview2_version
        .clone()
        .or_else(|| crate::webview2::ensure_webview2_runtime().ok());
    let windows = crate::webview2::windows_build();
    let state = bridge.state();
    let view = view(&state);
    let range = &state.attached.runner.protocol_range;
    let negotiated = &state.attached.runner.negotiated;
    let unknown = || "unknown".to_string();
    let mut lines = vec![
        "Apollo Desktop diagnostics".to_string(),
        format!("desktop_version: {}", env!("CARGO_PKG_VERSION")),
        format!("runner_version: {}", state.attached.runner.service_version),
        format!(
            "protocol_range: {}.{}-{}.{}",
            range.major, range.min_minor, range.major, range.max_minor
        ),
        format!(
            "protocol_negotiated: {}.{}",
            negotiated.major, negotiated.minor
        ),
        format!("schema_version: {}", state.attached.runner.schema_version),
        format!("attach_state: {}", view.state),
        format!(
            "attach_code: {}",
            view.code.unwrap_or_else(|| "none".into())
        ),
        format!("generation: {}", state.attached.g),
        format!("profile_id: {}", state.attached.profile_id),
        format!("instance_id: {}", state.attached.instance_id),
        format!("profile_root: {}", view.profile_root_display),
        format!("runner_owned_by_desktop: {}", view.runner_owned_by_desktop),
        format!("webview2_runtime: {}", webview2.unwrap_or_else(unknown)),
        format!("windows_build: {}", windows.unwrap_or_else(unknown)),
        format!("warnings: {}", view.warnings.join(", ")),
    ];
    if let Some(pid) = state.unconfirmed_pid {
        lines.push(format!("shutdown_unconfirmed_pid: {pid}"));
    }
    lines.push("recent_errors:".to_string());
    lines.extend(
        state
            .recent_errors
            .iter()
            .map(|(at, code)| format!("  {at} {code}")),
    );
    let text = lines.join("\n") + "\n";
    Ok(super::redact(&text, &state.attached.client.discovery()))
}
