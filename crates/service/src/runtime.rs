use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use apollo_core::protocol::Range;
use chrono::{DateTime, Duration, Utc};
use tokio::sync::{oneshot, watch, Notify};
use uuid::Uuid;

/// Time source abstraction used by the state owner and execution worker for
/// decision expiry and restart recovery.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Deterministic controllable clock for integration tests (e.g. decision expiry).
#[derive(Debug, Clone)]
pub struct ManualClock {
    current: Arc<Mutex<DateTime<Utc>>>,
}

impl ManualClock {
    pub fn new(initial: DateTime<Utc>) -> Self {
        Self {
            current: Arc::new(Mutex::new(initial)),
        }
    }

    pub fn advance(&self, delta: Duration) {
        let mut guard = self.current.lock().expect("manual clock lock");
        *guard += delta;
    }

    pub fn set(&self, time: DateTime<Utc>) {
        let mut guard = self.current.lock().expect("manual clock lock");
        *guard = time;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.current.lock().expect("manual clock lock")
    }
}

#[derive(Clone)]
pub struct RuntimeState {
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub bearer_token: Arc<String>,
    pub started_at: DateTime<Utc>,
    pub protocol_range: Range,
    pub db_schema_version: i64,
    port: Arc<AtomicU16>,
    draining: Arc<AtomicBool>,
    drain_notify: Arc<Notify>,
    shutdown_enabled: Arc<AtomicBool>,
}

impl RuntimeState {
    pub fn new(
        profile_id: Uuid,
        instance_id: Uuid,
        bearer_token: String,
        db_schema_version: i64,
    ) -> Self {
        Self {
            profile_id,
            instance_id,
            bearer_token: Arc::new(bearer_token),
            started_at: Utc::now(),
            protocol_range: apollo_core::protocol::PROTOCOL_RANGE,
            db_schema_version,
            port: Arc::new(AtomicU16::new(0)),
            draining: Arc::new(AtomicBool::new(false)),
            drain_notify: Arc::new(Notify::new()),
            shutdown_enabled: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    pub fn begin_draining(&self) {
        self.draining.store(true, Ordering::SeqCst);
        self.drain_notify.notify_waiters();
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }

    pub fn drain_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.drain_notify)
    }

    pub fn set_shutdown_enabled(&self, enabled: bool) {
        self.shutdown_enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn shutdown_enabled(&self) -> bool {
        self.shutdown_enabled.load(Ordering::SeqCst)
    }
}

/// Latches the first authenticated shutdown request and signals the accept loop.
#[derive(Clone)]
pub struct ShutdownController {
    accepted: Arc<AtomicBool>,
    accept_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    foreground: watch::Sender<bool>,
}

impl ShutdownController {
    pub fn new(accept_tx: oneshot::Sender<()>) -> Self {
        let (foreground, _) = watch::channel(false);
        Self {
            accepted: Arc::new(AtomicBool::new(false)),
            accept_tx: Arc::new(Mutex::new(Some(accept_tx))),
            foreground,
        }
    }

    pub fn subscribe_foreground(&self) -> watch::Receiver<bool> {
        self.foreground.subscribe()
    }

    fn latch_foreground(&self) {
        let _ = self.foreground.send(true);
    }

    /// First accepted HTTP shutdown: mark draining and wake serve_foreground.
    /// Returns `true` when this call is the first accept (`already_draining: false`).
    /// Caller must invoke [`Self::signal_accept_loop`] after any overlap hold.
    pub fn accept_http(&self, runtime: &RuntimeState) -> bool {
        let first = !self.accepted.swap(true, Ordering::SeqCst);
        if first {
            runtime.begin_draining();
            self.latch_foreground();
        }
        first
    }

    /// Foreground / test shutdown path: ensure accept loop stops even without HTTP.
    pub fn force_signal(&self, runtime: &RuntimeState) {
        self.accepted.store(true, Ordering::SeqCst);
        if !runtime.is_draining() {
            runtime.begin_draining();
        }
        self.latch_foreground();
        self.signal_accept_loop();
    }

    pub fn signal_accept_loop(&self) {
        if let Some(tx) = self.accept_tx.lock().expect("shutdown accept_tx").take() {
            let _ = tx.send(());
        }
    }

    pub fn is_accepted(&self) -> bool {
        self.accepted.load(Ordering::SeqCst)
    }
}
