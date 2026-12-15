use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use apollo_core::protocol::Range;
use chrono::{DateTime, Duration, Utc};
use tokio::sync::Notify;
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
}
