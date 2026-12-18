//! Desktop bounded diagnostics writer (O1.2a.2). Settings toggle wiring is O1.3.

use std::path::Path;

use apollo_client::diagnostics::{DiagnosticsSink, FileWriterConfig};
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields};
use chrono::Utc;

pub struct DesktopDiagnostics {
    sink: Option<DiagnosticsSink>,
}

impl DesktopDiagnostics {
    pub fn start(root: &Path) -> Self {
        let sink = DiagnosticsSink::start(
            root.to_path_buf(),
            FileWriterConfig {
                prefix: "desktop",
                slots: 2,
            },
            false,
        );
        Self { sink }
    }

    pub fn emit_attach(&self, attach_gen: u64) {
        let Some(sink) = self.sink.as_ref() else {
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
        sink.try_emit_worker_fence(&event);
    }
}

impl Drop for DesktopDiagnostics {
    fn drop(&mut self) {
        if let Some(mut sink) = self.sink.take() {
            sink.shutdown();
        }
    }
}
