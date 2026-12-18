//! Runner-owned diagnostics preference and file sink bootstrap.

use std::path::Path;

use anyhow::{Context, Result};
use apollo_client::diagnostics::{
    ensure_logs_dir, pref_path, read_pref_epoch, DiagnosticsSink, FileWriterConfig,
};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState, PrefWriter,
    META_DIAG_PREF_CREATED,
};
use chrono::Utc;

use crate::store::StateStore;

#[cfg(windows)]
use apollo_client::diagnostics::create_new_pref;

pub struct RunnerDiagnostics {
    sink: Option<DiagnosticsSink>,
}

impl RunnerDiagnostics {
    pub fn initialize(data_root: &Path, store: &StateStore) -> Self {
        let pref_ok = initialize_pref_file(data_root, store).is_ok();
        if !pref_ok {
            return Self { sink: None };
        }
        let Ok(logs) = ensure_logs_dir(data_root) else {
            return Self { sink: None };
        };
        let sink = DiagnosticsSink::start(
            data_root.to_path_buf(),
            logs,
            FileWriterConfig {
                prefix: "runner",
                slots: 4,
            },
        );
        if let Some(ref s) = sink {
            if let Some(epoch) = read_pref_epoch(&pref_path(data_root)) {
                emit_runner_start(s, epoch);
            }
        }
        Self { sink }
    }

    pub fn sink(&self) -> Option<&DiagnosticsSink> {
        self.sink.as_ref()
    }
}

impl Drop for RunnerDiagnostics {
    fn drop(&mut self) {
        if let Some(mut sink) = self.sink.take() {
            sink.shutdown();
        }
    }
}

fn initialize_pref_file(data_root: &Path, store: &StateStore) -> Result<()> {
    let path = pref_path(data_root);
    let reserved = store.with_connection(|conn| {
        let exists: bool = conn
            .prepare("SELECT 1 FROM meta WHERE key = ?1 LIMIT 1")?
            .exists(rusqlite::params![META_DIAG_PREF_CREATED])
            .context("meta lookup")?;
        Ok(exists)
    })?;
    if path.exists() {
        if !reserved {
            reserve_meta(store)?;
        }
        return Ok(());
    }
    if reserved {
        return Ok(());
    }
    reserve_meta(store)?;
    #[cfg(windows)]
    {
        let secs = utc_secs();
        let bytes = PrefRecord::encode(PrefState::On, PrefWriter::RunnerInit, secs);
        create_new_pref(&path, &bytes).context("create diagnostics.pref")?;
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    Ok(())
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

fn emit_runner_start(sink: &DiagnosticsSink, epoch: apollo_client::diagnostics::PrefEpoch) {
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
