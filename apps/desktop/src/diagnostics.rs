//! Desktop bounded diagnostics writer (O1.2a.2) and what Settings reads about it (O1.3).

use std::path::{Path, PathBuf};

use apollo_client::diagnostics::{
    pref_path, read_pref_epoch, DiagnosticsProducer, DiagnosticsSink, FileWriterConfig, PrefEpoch,
};
use apollo_core::diagnostics::{DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefState};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;

struct DiagnosticsInner {
    sink: DiagnosticsSink,
    producer: DiagnosticsProducer,
}

pub struct DesktopDiagnostics {
    inner: Option<DiagnosticsInner>,
    root: PathBuf,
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
        .map(|(sink, producer)| DiagnosticsInner { sink, producer });
        Self {
            inner,
            root: data_root,
        }
    }

    pub fn emit_attach(&self, attach_gen: u64) {
        self.handle().emit_attach(attach_gen);
    }

    /// What the bridge needs: the profile root and an enqueue handle. The writer thread stays here.
    pub fn handle(&self) -> DiagnosticsHandle {
        DiagnosticsHandle {
            root: self.root.clone(),
            producer: self.inner.as_ref().map(|inner| inner.producer.clone()),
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

/// Enqueues Desktop events and locates `diagnostics.pref` and `logs/`. Every append still passes
/// the writer gate, so a handle that outlives the writer writes nothing.
#[derive(Clone)]
pub struct DiagnosticsHandle {
    root: PathBuf,
    producer: Option<DiagnosticsProducer>,
}

impl DiagnosticsHandle {
    pub fn pref_path(&self) -> PathBuf {
        pref_path(&self.root)
    }

    /// Whether this process started its writer thread.
    pub fn writer_started(&self) -> bool {
        self.producer.is_some()
    }

    pub fn emit_attach(&self, attach_gen: u64) {
        self.emit(
            DiagEventName::Attach,
            DiagFields {
                pid: Some(std::process::id()),
                attach_gen: u32::try_from(attach_gen).ok(),
                ..Default::default()
            },
            None,
        );
    }

    /// The first record of a confirmed On, bound to that preference generation.
    pub fn emit_logging_enabled(&self, epoch: PrefEpoch) {
        self.emit(
            DiagEventName::LoggingEnabled,
            DiagFields {
                pid: Some(std::process::id()),
                ..Default::default()
            },
            Some(epoch),
        );
    }

    fn emit(&self, ev: DiagEventName, fields: DiagFields, epoch: Option<PrefEpoch>) {
        let Some(producer) = self.producer.as_ref() else {
            return;
        };
        let event = DiagEvent {
            v: DiagEvent::SCHEMA_V,
            ts: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            c: DiagComponent::Desktop,
            ev,
            fields,
        };
        match epoch {
            Some(epoch) => producer.try_emit_with_epoch(epoch, &event),
            None => producer.try_emit(&event),
        }
    }

    /// Observed metadata of the bounded files. It shows what exists, not whether a writer works.
    pub fn observe_logs(&self) -> LogsObservation {
        observe_logs(&self.root.join("logs"))
    }
}

/// Count, size and newest write time of one writer's files.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct LogFiles {
    pub files: u32,
    pub bytes: u64,
    pub last_write: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LogsObservation {
    /// No `logs/` folder yet. The runner creates it on its first validated append.
    Absent,
    /// `logs/` is not a plain folder. Writers refuse it too.
    Unsafe,
    Present {
        runner: LogFiles,
        desktop: LogFiles,
    },
}

/// At most this many entries are looked at. The writers keep six files.
const MAX_ENTRIES: usize = 64;
const REPARSE_POINT: u32 = 0x400;

fn observe_logs(dir: &Path) -> LogsObservation {
    use std::os::windows::fs::MetadataExt;

    let meta = match std::fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return LogsObservation::Absent,
        Err(_) => return LogsObservation::Unsafe,
    };
    if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
        return LogsObservation::Unsafe;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return LogsObservation::Unsafe;
    };
    let mut runner = Tally::default();
    let mut desktop = Tally::default();
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let tally = match writer_of(name) {
            Some("runner") => &mut runner,
            Some(_) => &mut desktop,
            None => continue,
        };
        // Directory listing data. Nothing is opened, so no writer is disturbed.
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.file_attributes() & REPARSE_POINT != 0 {
            continue;
        }
        tally.add(meta.len(), meta.modified().ok());
    }
    LogsObservation::Present {
        runner: runner.finish(),
        desktop: desktop.finish(),
    }
}

/// `runner.<slot>.jsonl` or `desktop.<slot>.jsonl`.
fn writer_of(name: &str) -> Option<&'static str> {
    let (writer, rest) = name.split_once('.')?;
    let slot = rest.strip_suffix(".jsonl")?;
    if slot.is_empty() || !slot.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match writer {
        "runner" => Some("runner"),
        "desktop" => Some("desktop"),
        _ => None,
    }
}

#[derive(Default)]
struct Tally {
    files: u32,
    bytes: u64,
    newest: Option<std::time::SystemTime>,
}

impl Tally {
    fn add(&mut self, bytes: u64, modified: Option<std::time::SystemTime>) {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        if let Some(modified) = modified {
            self.newest = Some(self.newest.map_or(modified, |newest| newest.max(modified)));
        }
    }

    fn finish(self) -> LogFiles {
        LogFiles {
            files: self.files,
            bytes: self.bytes,
            last_write: self
                .newest
                .map(|time| DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Secs, true)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_writer_slots_are_counted() {
        assert_eq!(writer_of("runner.0.jsonl"), Some("runner"));
        assert_eq!(writer_of("desktop.1.jsonl"), Some("desktop"));
        for other in [
            "runner.jsonl",
            "runner..jsonl",
            "runner.a.jsonl",
            "runner.0.jsonl.tmp",
            "other.0.jsonl",
            "desktop.0.json",
        ] {
            assert_eq!(writer_of(other), None, "{other}");
        }
    }
}
