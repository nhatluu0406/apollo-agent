//! Desktop bounded diagnostics writer (O1.2a.2). Settings toggle wiring is O1.3.

use std::path::{Path, PathBuf};

use apollo_client::diagnostics::{
    pref_path, read_pref_epoch, DiagnosticsProducer, DiagnosticsSink, FileWriterConfig, PrefEpoch,
};
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefState};
use chrono::Utc;

struct DiagnosticsInner {
    data_root: PathBuf,
    sink: DiagnosticsSink,
    producer: DiagnosticsProducer,
}

pub struct DesktopDiagnostics {
    inner: Option<DiagnosticsInner>,
}

impl DesktopDiagnostics {
    pub fn start(root: &Path) -> Self {
        let data_root = root.to_path_buf();
        let initial_epoch = read_pref_epoch(&pref_path(&data_root)).unwrap_or(PrefEpoch {
            state: PrefState::On,
            updated_utc_secs: 0,
            generation: 0,
        });
        let inner = DiagnosticsSink::start(
            data_root.clone(),
            FileWriterConfig {
                prefix: "desktop",
                slots: 2,
            },
            false,
            initial_epoch,
        )
        .map(|(sink, producer)| DiagnosticsInner {
            data_root,
            sink,
            producer,
        });
        Self { inner }
    }

    pub fn emit_attach(&self, attach_gen: u64) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        let event = DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            c: DiagComponent::Desktop,
            ev: DiagEventName::Attach,
            fields: DiagFields {
                pid: Some(std::process::id()),
                attach_gen: u32::try_from(attach_gen).ok(),
                ..Default::default()
            },
        };
        if let Some(epoch) = read_pref_epoch(&pref_path(&inner.data_root)) {
            inner.producer.try_emit_with_epoch(epoch, &event);
        } else {
            inner.producer.try_emit(&event);
        }
    }
}

impl Drop for DesktopDiagnostics {
    fn drop(&mut self) {
        if let Some(mut inner) = self.inner.take() {
            inner.sink.shutdown();
        }
    }
}