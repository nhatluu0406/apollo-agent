use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;

use apollo_core::protocol::Range;
use chrono::{DateTime, Utc};
use tokio::sync::Notify;
use uuid::Uuid;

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
