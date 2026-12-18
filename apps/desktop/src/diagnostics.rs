//! Desktop bounded diagnostics writer (O1.2a.2). Settings toggle wiring is O1.3.

use std::path::Path;

use apollo_client::diagnostics::{
    ensure_logs_dir, read_pref_epoch, DiagnosticsSink, FileWriterConfig,
};

pub struct DesktopDiagnostics {
    sink: Option<DiagnosticsSink>,
}

impl DesktopDiagnostics {
    pub fn start(root: &Path) -> Self {
        let logs = match ensure_logs_dir(root) {
            Ok(dir) if dir.exists() => dir,
            _ => return Self { sink: None },
        };
        let sink = DiagnosticsSink::start(
            root.to_path_buf(),
            logs,
            FileWriterConfig {
                prefix: "desktop",
                slots: 2,
            },
        );
        if sink.is_some() {
            let _epoch = read_pref_epoch(&apollo_client::diagnostics::pref_path(root));
        }
        Self { sink }
    }
}

impl Drop for DesktopDiagnostics {
    fn drop(&mut self) {
        if let Some(mut sink) = self.sink.take() {
            sink.shutdown();
        }
    }
}
