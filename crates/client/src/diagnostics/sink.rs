//! Bounded diagnostics file sink (one dedicated thread per process).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use apollo_core::diagnostics::DiagEvent;

use super::pref_gate::{pref_path, with_append_gate, PrefEpoch};
use super::writer::{FileWriterConfig, JsonlWriter};

const QUEUE_CAP: usize = 256;
const SHUTDOWN_DRAIN: Duration = Duration::from_millis(500);
const WRITE_STALL: Duration = Duration::from_millis(2000);

struct QueuedRecord {
    line: Vec<u8>,
    epoch: PrefEpoch,
}

pub struct DiagnosticsSink {
    tx: Option<SyncSender<QueuedRecord>>,
    disabled: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DiagnosticsSink {
    pub fn start(
        data_root: PathBuf,
        logs_dir: PathBuf,
        writer_config: FileWriterConfig,
    ) -> Option<Self> {
        let (tx, rx) = sync_channel(QUEUE_CAP);
        let disabled = Arc::new(AtomicBool::new(false));
        let disabled_worker = disabled.clone();
        let pref = pref_path(&data_root);
        let join = thread::Builder::new()
            .name("apollo-diagnostics".into())
            .spawn(move || worker_loop(rx, pref, logs_dir, writer_config, disabled_worker))
            .ok()?;
        Some(Self {
            tx: Some(tx),
            disabled,
            join: Some(join),
        })
    }

    pub fn try_emit(&self, epoch: PrefEpoch, event: &DiagEvent) {
        if self.disabled.load(Ordering::Relaxed) {
            return;
        }
        let Ok(line) = event.encode_line() else {
            return;
        };
        let record = QueuedRecord { line, epoch };
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(record);
        }
    }

    pub fn shutdown(&mut self) {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for DiagnosticsSink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    rx: std::sync::mpsc::Receiver<QueuedRecord>,
    pref_path: PathBuf,
    logs_dir: PathBuf,
    writer_config: FileWriterConfig,
    disabled: Arc<AtomicBool>,
) {
    let Ok(mut files) = JsonlWriter::open(logs_dir, writer_config) else {
        disabled.store(true, Ordering::Relaxed);
        return;
    };
    loop {
        match rx.recv() {
            Ok(record) => {
                if disabled.load(Ordering::Relaxed) {
                    continue;
                }
                if !record.epoch.allows_append() {
                    continue;
                }
                let started = Instant::now();
                let write_result =
                    with_append_gate(&pref_path, record.epoch, || files.append_line(&record.line));
                match write_result {
                    Ok(Some(Err(_))) | Err(_) => {
                        disabled.store(true, Ordering::Relaxed);
                    }
                    Ok(None) => {}
                    Ok(Some(Ok(()))) => {}
                }
                if started.elapsed() > WRITE_STALL {
                    disabled.store(true, Ordering::Relaxed);
                }
            }
            Err(_) => {
                let deadline = Instant::now() + SHUTDOWN_DRAIN;
                loop {
                    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        Ok(record) => {
                            if disabled.load(Ordering::Relaxed) {
                                continue;
                            }
                            let _ = with_append_gate(&pref_path, record.epoch, || {
                                files.append_line(&record.line)
                            });
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            while rx.try_recv().is_ok() {}
                            return;
                        }
                    }
                }
            }
        }
    }
}

pub fn read_pref_epoch(path: &Path) -> Option<PrefEpoch> {
    #[cfg(windows)]
    {
        use crate::profile::win::HandleGuard;

        let handle = super::pref_win::open_pref_read_gate(path).ok()?;
        let _g = HandleGuard(handle);
        let record = super::pref_win::read_pref_handle(handle).ok()?;
        return Some(PrefEpoch {
            state: record.state,
            updated_utc_secs: record.updated_utc_secs,
        });
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}
