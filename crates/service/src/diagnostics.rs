//! Runner-owned diagnostics preference and file sink bootstrap.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use anyhow::{Context, Result};
use apollo_client::diagnostics::{
    pref_path, read_pref_epoch, DiagnosticsSink, FileWriterConfig, PrefEpoch,
};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState,
    META_DIAG_PREF_CREATED,
};
use chrono::Utc;

use crate::store::StateStore;

#[cfg(windows)]
use apollo_client::diagnostics::create_new_pref;

struct DiagHub {
    root: PathBuf,
    sink: Weak<DiagnosticsSink>,
}

static DIAG_HUB: OnceLock<Mutex<DiagHub>> = OnceLock::new();

pub struct RunnerDiagnostics {
    sink: Option<Arc<DiagnosticsSink>>,
}

impl RunnerDiagnostics {
    pub fn initialize(data_root: &Path, store: &StateStore) -> Self {
        let Some(init_secs) = initialize_pref_file(data_root, store) else {
            return Self { sink: None };
        };
        let Some(sink) = DiagnosticsSink::start(
            data_root.to_path_buf(),
            FileWriterConfig {
                prefix: "runner",
                slots: 4,
            },
            true,
        ) else {
            return Self { sink: None };
        };
        let arc = Arc::new(sink);
        install_runner_sink(data_root, Arc::clone(&arc));
        let epoch = read_pref_epoch(&pref_path(data_root)).unwrap_or(PrefEpoch {
            state: PrefState::On,
            updated_utc_secs: init_secs,
            generation: 1,
        });
        emit_runner_start(&arc, epoch);
        Self { sink: Some(arc) }
    }

    pub fn sink(&self) -> Option<&DiagnosticsSink> {
        self.sink.as_deref()
    }
}

impl Drop for RunnerDiagnostics {
    fn drop(&mut self) {
        clear_runner_sink();
        if let Some(sink) = self.sink.take() {
            if let Ok(mut unique) = Arc::try_unwrap(sink) {
                unique.shutdown();
            }
        }
    }
}

fn install_runner_sink(root: &Path, sink: Arc<DiagnosticsSink>) {
    let hub = DiagHub {
        root: root.to_path_buf(),
        sink: Arc::downgrade(&sink),
    };
    if let Some(lock) = DIAG_HUB.get() {
        if let Ok(mut existing) = lock.lock() {
            *existing = hub;
        }
    } else {
        let _ = DIAG_HUB.set(Mutex::new(hub));
    }
}

fn clear_runner_sink() {
    if let Some(lock) = DIAG_HUB.get() {
        if let Ok(mut hub) = lock.lock() {
            hub.sink = Weak::new();
        }
    }
}

/// Typed runner operational diagnostic from executor/provider threads (not HTTP handlers).
pub fn note_provider_failure(code: &'static str) {
    let Some(lock) = DIAG_HUB.get() else {
        return;
    };
    let Ok(hub) = lock.lock() else {
        return;
    };
    let Some(sink) = hub.sink.upgrade() else {
        return;
    };
    let Some(epoch) = read_pref_epoch(&pref_path(&hub.root)) else {
        return;
    };
    emit_runner_operational(&sink, epoch, DiagEventName::ProviderFailure, code);
}

fn initialize_pref_file(data_root: &Path, store: &StateStore) -> Option<u32> {
    let path = pref_path(data_root);
    let reserved = store
        .with_connection(|conn| {
            let exists: bool = conn
                .prepare("SELECT 1 FROM meta WHERE key = ?1 LIMIT 1")?
                .exists(rusqlite::params![META_DIAG_PREF_CREATED])
                .context("meta lookup")?;
            Ok(exists)
        })
        .unwrap_or(false);
    if path.exists() {
        if !reserved {
            let _ = reserve_meta(store);
        }
        return read_init_secs(&path);
    }
    if reserved {
        return None;
    }
    if reserve_meta(store).is_err() {
        return None;
    }
    #[cfg(windows)]
    {
        let secs = utc_secs();
        let bytes = PrefRecord::encode_on_runner_init(secs);
        if create_new_pref(&path, &bytes).is_err() {
            return None;
        }
        return Some(secs);
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

#[cfg(windows)]
fn read_init_secs(path: &Path) -> Option<u32> {
    read_pref_epoch(path).map(|e| e.updated_utc_secs)
}

#[cfg(not(windows))]
fn read_init_secs(_path: &Path) -> Option<u32> {
    None
}

fn reserve_meta(store: &StateStore) -> Result<()> {
    store.with_connection(|conn| {
        conn.execute(
            "INSERT OR IGNORE INTO meta (key, value) VALUES (?1, '1')",
            rusqlite::params![META_DIAG_PREF_CREATED],
        )?;
        Ok(())
    })
}

fn utc_secs() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}

pub fn emit_runner_operational(
    sink: &DiagnosticsSink,
    epoch: PrefEpoch,
    name: DiagEventName,
    code: &'static str,
) {
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        c: DiagComponent::Runner,
        ev: name,
        fields: DiagFields {
            code: Some(code),
            ..Default::default()
        },
    };
    sink.try_emit(epoch, &event);
}

fn emit_runner_start(sink: &DiagnosticsSink, epoch: PrefEpoch) {
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        c: DiagComponent::Runner,
        ev: DiagEventName::RunnerStart,
        fields: DiagFields {
            pid: Some(std::process::id()),
            build: Some(apollo_core::SERVICE_VERSION),
            ..Default::default()
        },
    };
    sink.try_emit(epoch, &event);
}
