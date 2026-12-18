//! Runner-owned diagnostics preference and file sink bootstrap.

use std::path::Path;

use anyhow::{Context, Result};
use apollo_client::diagnostics::{
    pref_path, read_pref_epoch, DiagnosticsProducer, DiagnosticsSink, FileWriterConfig, PrefEpoch,
};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState,
    META_DIAG_PREF_CREATED,
};
use chrono::Utc;

use crate::store::StateStore;

#[cfg(windows)]
use apollo_client::diagnostics::create_new_pref;

struct DiagnosticsInner {
    sink: DiagnosticsSink,
    producer: DiagnosticsProducer,
}

pub struct RunnerDiagnostics {
    inner: Option<DiagnosticsInner>,
}

impl RunnerDiagnostics {
    pub fn initialize(data_root: &Path, store: &StateStore) -> Self {
        let Some(init_secs) = initialize_pref_file(data_root, store) else {
            return Self { inner: None };
        };
        let initial_epoch = read_pref_epoch(&pref_path(data_root)).unwrap_or(PrefEpoch {
            state: PrefState::On,
            updated_utc_secs: init_secs,
            generation: 1,
        });
        let Some((sink, producer)) = DiagnosticsSink::start(
            data_root.to_path_buf(),
            FileWriterConfig {
                prefix: "runner",
                slots: 4,
            },
            true,
            initial_epoch,
        ) else {
            return Self { inner: None };
        };
        emit_runner_start(&producer, initial_epoch);
        Self {
            inner: Some(DiagnosticsInner { sink, producer }),
        }
    }

    pub fn producer(&self) -> Option<DiagnosticsProducer> {
        self.inner.as_ref().map(|i| i.producer.clone())
    }
}

impl Drop for RunnerDiagnostics {
    fn drop(&mut self) {
        if let Some(mut inner) = self.inner.take() {
            inner.sink.shutdown();
        }
    }
}

/// Typed runner operational diagnostic (executor thread only; no `diagnostics.pref` read).
pub fn emit_provider_failure(producer: &DiagnosticsProducer, code: &'static str) {
    let event = DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        c: DiagComponent::Runner,
        ev: DiagEventName::ProviderFailure,
        fields: DiagFields {
            code: Some(code),
            ..Default::default()
        },
    };
    producer.try_emit(&event);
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

fn emit_runner_start(producer: &DiagnosticsProducer, epoch: PrefEpoch) {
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
    producer.try_emit_with_epoch(epoch, &event);
}