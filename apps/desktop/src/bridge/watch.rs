//! Per-run watches with cursor recovery across attach generations (contract 4.6).
//!
//! One task follows a run on one generation. It emits under the bridge lock, after checking that
//! its generation is still current, so a delivery never carries a stale `g` and the cursor never
//! passes an event that the renderer did not get.

use std::collections::HashMap;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::ClientError;
use apollo_core::wire::Event;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::async_runtime::JoinHandle;
use tauri::ipc::Request;
use tauri::{AppHandle, Manager, State, WebviewWindow, Wry};
use uuid::Uuid;

use super::{accept, Bridge, BridgeError, BridgeState, Disposition, Link, RunArgs};

pub(super) const WATCH_EVENT: &str = "apollo://watch";
const MAX_WATCHES: usize = 16;
/// Stream ends without a new event before the runner counts as lost.
const MAX_QUIET_REOPENS: u64 = 3;

#[derive(Default)]
pub(super) struct Watches {
    runs: HashMap<Uuid, Entry>,
}

struct Entry {
    subscription_id: Uuid,
    /// Kept across generations, so a later generation resumes after it.
    last_applied_seq: Option<i64>,
    /// Generation of the task that follows the run now.
    task_g: Option<u64>,
    task: Option<JoinHandle<()>>,
}

/// A watch the bridge closed by itself.
pub(super) struct Closed {
    run_id: Uuid,
    subscription_id: Uuid,
}

impl Watches {
    pub(super) fn close_all(&mut self) -> Vec<Closed> {
        let runs = std::mem::take(&mut self.runs);
        runs.into_iter()
            .map(|(run_id, entry)| {
                if let Some(task) = entry.task {
                    task.abort();
                }
                Closed {
                    run_id,
                    subscription_id: entry.subscription_id,
                }
            })
            .collect()
    }

    /// Watches without a task on generation `g`, marked as started on it, with their cursors.
    pub(super) fn claim_pending(&mut self, g: u64) -> Vec<(Uuid, Option<i64>)> {
        let waiting = self.runs.iter_mut().filter(|(_, e)| e.task_g != Some(g));
        waiting
            .map(|(run_id, entry)| {
                if let Some(task) = entry.task.take() {
                    task.abort();
                }
                entry.task_g = Some(g);
                (*run_id, entry.last_applied_seq)
            })
            .collect()
    }

    pub(super) fn set_task(&mut self, run_id: Uuid, g: u64, task: JoinHandle<()>) {
        match self.runs.get_mut(&run_id) {
            Some(entry) if entry.task_g == Some(g) => entry.task = Some(task),
            _ => task.abort(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WatchView {
    g: u64,
    subscription_id: Uuid,
    run_id: Uuid,
    state: &'static str,
}

/// Open a watch, or join the one that already follows the run.
#[tauri::command]
pub(super) async fn watch_open(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<WatchView, BridgeError> {
    let RunArgs { run_id } = accept(&window, &request)?;
    let view = {
        let mut state = bridge.state();
        let g = state.attached.g;
        let live = matches!(state.link, Link::Attached);
        let watches = &mut state.watches.runs;
        if !watches.contains_key(&run_id) && watches.len() >= MAX_WATCHES {
            let message = "Too many runs are watched at once.";
            return Err(BridgeError::rejected("invalid_request", message));
        }
        let entry = watches.entry(run_id).or_insert_with(|| Entry {
            subscription_id: Uuid::new_v4(),
            last_applied_seq: None,
            task_g: None,
            task: None,
        });
        WatchView {
            g,
            subscription_id: entry.subscription_id,
            run_id,
            state: if live { "open" } else { "recovering" },
        }
    };
    bridge.wake.notify_one();
    Ok(view)
}

#[tauri::command]
pub(super) async fn watch_close(
    window: WebviewWindow,
    request: Request<'_>,
    bridge: State<'_, Bridge>,
) -> Result<(), BridgeError> {
    let RunArgs { run_id } = accept(&window, &request)?;
    let entry = bridge.state().watches.runs.remove(&run_id);
    if let Some(task) = entry.and_then(|entry| entry.task) {
        task.abort();
    }
    Ok(())
}

pub(super) fn emit_closed(bridge: &Bridge, g: u64, closed: &Closed, reason: &str) {
    bridge.emit(
        WATCH_EVENT,
        json!({ "g": g, "run_id": closed.run_id, "subscription_id": closed.subscription_id,
                "kind": "closed", "reason": reason }),
    );
}

/// How a task ended.
enum End {
    /// The watch is over: `terminal`, or the code that closed it.
    Closed(String),
    /// The runner stopped answering. The next generation resumes the watch.
    Lost(String),
    /// A newer generation or a close took over.
    Superseded,
}

/// Follow `run_id` on generation `g`, after `after` or from a fresh snapshot.
pub(super) async fn follow(
    app: AppHandle<Wry>,
    run_id: Uuid,
    g: u64,
    client: ApiClient,
    after: Option<i64>,
) {
    let bridge = app.state::<Bridge>();
    let mut follower = Follower {
        bridge: &bridge,
        run_id,
        g,
        client: &client,
        last: after,
        quiet: 0,
    };
    let end = follower.run().await;
    finish(&bridge, run_id, g, end);
}

fn finish(bridge: &Bridge, run_id: Uuid, g: u64, end: End) {
    let lost = {
        let mut state = bridge.state();
        let owns = |state: &BridgeState| {
            let entry = state.watches.runs.get(&run_id);
            entry.is_some_and(|entry| entry.task_g == Some(g))
        };
        match end {
            End::Superseded => return,
            End::Closed(reason) => {
                if owns(&state) && state.attached.g == g {
                    let entry = state.watches.runs.remove(&run_id).unwrap();
                    let closed = Closed {
                        run_id,
                        subscription_id: entry.subscription_id,
                    };
                    emit_closed(bridge, g, &closed, &reason);
                }
                None
            }
            End::Lost(code) => {
                // Stop the generation first, so the engine does not restart the watch on it.
                super::lose(&mut state, g, &code);
                if owns(&state) && state.attached.g == g {
                    let entry = state.watches.runs.get_mut(&run_id).unwrap();
                    entry.task_g = None;
                    entry.task = None;
                    let subscription_id = entry.subscription_id;
                    bridge.emit(
                        WATCH_EVENT,
                        json!({ "g": g, "run_id": run_id, "subscription_id": subscription_id,
                                "kind": "state", "state": "recovering" }),
                    );
                }
                Some(code)
            }
        }
    };
    if let Some(code) = lost {
        bridge.record_error(&code);
        bridge.wake.notify_one();
    }
}

struct Follower<'a> {
    bridge: &'a Bridge,
    run_id: Uuid,
    g: u64,
    client: &'a ApiClient,
    last: Option<i64>,
    quiet: u64,
}

impl Follower<'_> {
    async fn run(&mut self) -> End {
        loop {
            let step = match self.last {
                None => self.snapshot(false).await,
                Some(after) => self.stream(after).await,
            };
            if let Err(end) = step {
                return end;
            }
        }
    }

    /// One SSE connection after `after`, then its recovery.
    async fn stream(&mut self, after: i64) -> Result<(), End> {
        let failure = match self.client.open_watch(self.run_id, after).await {
            Ok(mut stream) => loop {
                match stream.next_event().await {
                    Ok(Some(event)) => self.event(event)?,
                    Ok(None) => break None,
                    Err(err) => break Some(err),
                }
            },
            Err(err) => Some(err),
        };
        match failure {
            Some(err) if matches!(err.code(), "cursor_expired" | "invalid_cursor") => {
                self.snapshot(true).await
            }
            Some(err) => Err(self.classify(&err)),
            None => self.stream_ended().await,
        }
    }

    /// Deliver one event in order, once.
    fn event(&mut self, event: Event) -> Result<(), End> {
        if event.run_id != self.run_id || self.last.is_some_and(|last| event.seq <= last) {
            return Ok(());
        }
        let (seq, terminal) = (event.seq, event.state.is_terminal());
        self.deliver(seq, json!({ "kind": "event", "data": event }))?;
        self.quiet = 0;
        if terminal {
            return Err(End::Closed("terminal".into()));
        }
        Ok(())
    }

    /// Read and emit the snapshot, then continue after its cursor.
    async fn snapshot(&mut self, stale: bool) -> Result<(), End> {
        let snapshot = match self.client.get_run(self.run_id).await {
            Ok(envelope) => envelope.data,
            Err(err) => return Err(self.classify(&err)),
        };
        let (seq, terminal) = (snapshot.cursor_seq, snapshot.state.is_terminal());
        // A settled run that this watch has not followed yet: replay its retained events. After an
        // expired cursor (`stale`) they are gone, so the snapshot stands alone.
        let replay = terminal && !stale && seq > 0;
        let payload = json!({ "kind": "snapshot", "stale": stale, "data": snapshot });
        self.deliver(if replay { 0 } else { seq }, payload)?;
        if terminal && !replay {
            return Err(End::Closed("terminal".into()));
        }
        Ok(())
    }

    /// The runner closed the stream. A terminal run whose last event was delivered is done.
    async fn stream_ended(&mut self) -> Result<(), End> {
        let snapshot = match self.client.get_run(self.run_id).await {
            Ok(envelope) => envelope.data,
            Err(err) => return Err(self.classify(&err)),
        };
        self.production_fence()?;
        let caught_up = self.last.is_some_and(|last| snapshot.cursor_seq <= last);
        if snapshot.state.is_terminal() && caught_up {
            self.assert_may_close_terminal()?;
            return Err(End::Closed("terminal".into()));
        }
        self.quiet += 1;
        if self.quiet >= MAX_QUIET_REOPENS {
            return Err(End::Lost("transport_interrupted".into()));
        }
        tokio::time::sleep(Duration::from_millis(250 * self.quiet)).await;
        Ok(())
    }

    fn classify(&mut self, err: &ClientError) -> End {
        if let Err(end) = self.production_fence() {
            return end;
        }
        let error = BridgeError::from_client(err, &self.client.discovery());
        if matches!(error.code.as_str(), "grant_revoked" | "not_found") {
            return End::Closed(error.code);
        }
        if error.disposition == Disposition::Unavailable {
            return End::Lost(error.code);
        }
        End::Closed(error.code)
    }

    /// After any shared-client read, refuse to use the body if the client moved to another instance.
    fn production_fence(&mut self) -> Result<(), End> {
        self.gate_commit()
    }

    /// Generation, instance, and task ownership for a terminal close.
    fn assert_may_close_terminal(&mut self) -> Result<(), End> {
        self.gate_commit()
    }

    /// One lock covers ownership and drift so an attach between checks cannot commit.
    fn gate_commit(&mut self) -> Result<(), End> {
        let mut state = self.bridge.state();
        if state.attached.g != self.g {
            return Err(End::Superseded);
        }
        let subscription_id = match state
            .watches
            .runs
            .get(&self.run_id)
            .filter(|entry| entry.task_g == Some(self.g))
        {
            Some(entry) => entry.subscription_id,
            None => return Err(End::Superseded),
        };
        if self.client.discovery().instance_id == state.attached.instance_id {
            return Ok(());
        }
        state.reattach_wanted = true;
        self.bridge.emit(
            WATCH_EVENT,
            json!({ "g": self.g, "run_id": self.run_id, "subscription_id": subscription_id,
                    "kind": "state", "state": "recovering" }),
        );
        drop(state);
        self.bridge.wake.notify_one();
        Err(End::Lost("instance_changed".into()))
    }

    /// Emit on the current generation only, and move the cursor with the emission.
    fn deliver(&mut self, seq: i64, mut payload: Value) -> Result<(), End> {
        let mut state = self.bridge.state();
        if state.attached.g != self.g {
            return Err(End::Superseded);
        }
        if self.client.discovery().instance_id != state.attached.instance_id {
            let subscription_id = state
                .watches
                .runs
                .get(&self.run_id)
                .filter(|entry| entry.task_g == Some(self.g))
                .map(|entry| entry.subscription_id);
            state.reattach_wanted = true;
            if let Some(subscription_id) = subscription_id {
                self.bridge.emit(
                    WATCH_EVENT,
                    json!({ "g": self.g, "run_id": self.run_id, "subscription_id": subscription_id,
                            "kind": "state", "state": "recovering" }),
                );
            }
            drop(state);
            self.bridge.wake.notify_one();
            return Err(End::Lost("instance_changed".into()));
        }
        let entry = state.watches.runs.get_mut(&self.run_id);
        let Some(entry) = entry.filter(|entry| entry.task_g == Some(self.g)) else {
            return Err(End::Superseded);
        };
        entry.last_applied_seq = Some(seq);
        payload["g"] = json!(self.g);
        payload["run_id"] = json!(self.run_id);
        payload["subscription_id"] = json!(entry.subscription_id);
        self.bridge.emit(WATCH_EVENT, payload);
        self.last = Some(seq);
        Ok(())
    }
}
