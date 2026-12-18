//! Bounded diagnostics file sink (one dedicated thread per process).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use apollo_core::diagnostics::DiagEvent;

use super::epoch_snapshot::EpochSnapshot;
use super::pref_gate::{pref_path, PrefEpoch};
use super::writer::FileWriterConfig;

const QUEUE_CAP: usize = 256;

enum EpochBinding {
    Exact(PrefEpoch),
}

struct QueuedRecord {
    line: Vec<u8>,
    epoch: EpochBinding,
}

/// Profile-scoped enqueue handle: clones channel + snapshot only (does not own the writer thread).
#[derive(Clone)]
pub struct DiagnosticsProducer {
    tx: SyncSender<QueuedRecord>,
    snapshot: EpochSnapshot,
    stopping: Arc<AtomicBool>,
}

impl DiagnosticsProducer {
    pub fn try_emit(&self, event: &DiagEvent) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let epoch = self.snapshot.load();
        if !epoch.allows_append() {
            return;
        }
        self.enqueue(epoch, event);
    }

    pub fn try_emit_with_epoch(&self, epoch: PrefEpoch, event: &DiagEvent) {
        if self.stopping.load(Ordering::SeqCst) || !epoch.allows_append() {
            return;
        }
        self.enqueue(epoch, event);
    }

    fn enqueue(&self, epoch: PrefEpoch, event: &DiagEvent) {
        let Ok(line) = event.encode_line() else {
            return;
        };
        let record = QueuedRecord {
            line,
            epoch: EpochBinding::Exact(epoch),
        };
        let _ = self.tx.try_send(record);
    }
}

pub struct DiagnosticsSink {
    tx: Option<SyncSender<QueuedRecord>>,
    stopping: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DiagnosticsSink {
    pub fn start(
        data_root: PathBuf,
        writer_config: FileWriterConfig,
        runner_may_create_logs: bool,
        initial_epoch: PrefEpoch,
    ) -> Option<(Self, DiagnosticsProducer)> {
        let snapshot = EpochSnapshot::new();
        snapshot.publish(initial_epoch);
        let (tx, rx) = sync_channel(QUEUE_CAP);
        let stopping = Arc::new(AtomicBool::new(false));
        let stopping_worker = stopping.clone();
        let disabled_worker = Arc::new(AtomicBool::new(false));
        let snapshot_worker = snapshot.clone();
        let pref = pref_path(&data_root);
        let producer = DiagnosticsProducer {
            tx: tx.clone(),
            snapshot: snapshot.clone(),
            stopping: stopping.clone(),
        };
        let join = thread::Builder::new()
            .name("apollo-diagnostics".into())
            .spawn(move || {
                worker_loop(
                    rx,
                    pref,
                    data_root,
                    writer_config,
                    runner_may_create_logs,
                    stopping_worker,
                    disabled_worker,
                    snapshot_worker,
                )
            })
            .ok()?;
        let sink = Self {
            tx: Some(tx),
            stopping,
            join: Some(join),
        };
        Some((sink, producer))
    }

    pub fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.tx.take();
        if let Some(join) = self.join.take() {
            #[cfg(windows)]
            super::gate_writer::cancel_wait_join(join);
            #[cfg(not(windows))]
            let _ = join.join();
        }
    }
}

impl Drop for DiagnosticsSink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn refresh_snapshot(snapshot: &EpochSnapshot, pref_path: &Path) {
    if let Some(epoch) = read_pref_epoch(pref_path) {
        snapshot.publish(epoch);
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn worker_loop(
    rx: std::sync::mpsc::Receiver<QueuedRecord>,
    pref_path: PathBuf,
    data_root: PathBuf,
    writer_config: FileWriterConfig,
    runner_may_create_logs: bool,
    stopping: Arc<AtomicBool>,
    disabled: Arc<AtomicBool>,
    snapshot: EpochSnapshot,
) {
    use super::gate_writer::{GateWriteError, GatedFileWriter};

    let mut writer = GatedFileWriter::new(data_root, writer_config, runner_may_create_logs);
    loop {
        if stopping.load(Ordering::SeqCst) {
            writer.close_active_slot();
            return;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(record) => {
                if stopping.load(Ordering::SeqCst) {
                    continue;
                }
                let EpochBinding::Exact(epoch) = record.epoch;
                if disabled.load(Ordering::Relaxed) || !epoch.allows_append() {
                    continue;
                }
                let gate = super::pref_gate::with_append_gate(&pref_path, epoch, || {
                    writer.append_line(&record.line, &stopping)
                });
                match gate {
                    Ok(Some(Err(GateWriteError::Stopping | GateWriteError::OperationAborted))) => {
                        writer.close_active_slot();
                    }
                    Ok(Some(Err(GateWriteError::SlotUnsafe | GateWriteError::Io(_)))) | Err(_) => {
                        disabled.store(true, Ordering::Relaxed);
                        writer.close_active_slot();
                    }
                    Ok(None) => {
                        writer.close_active_slot();
                        refresh_snapshot(&snapshot, &pref_path);
                        if snapshot.load().allows_append() {
                            disabled.store(false, Ordering::Relaxed);
                        }
                    }
                    Ok(Some(Ok(()))) => {
                        snapshot.publish(epoch);
                        disabled.store(false, Ordering::Relaxed);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                refresh_snapshot(&snapshot, &pref_path);
                if snapshot.load().allows_append() {
                    disabled.store(false, Ordering::Relaxed);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                writer.close_active_slot();
                return;
            }
        }
    }
}

#[cfg(not(windows))]
fn worker_loop(
    rx: std::sync::mpsc::Receiver<QueuedRecord>,
    _pref_path: PathBuf,
    _data_root: PathBuf,
    _writer_config: FileWriterConfig,
    _runner_may_create_logs: bool,
    _stopping: Arc<AtomicBool>,
    _disabled: Arc<AtomicBool>,
    _snapshot: EpochSnapshot,
) {
    loop {
        if _stopping.load(Ordering::SeqCst) {
            return;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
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
        Some(super::pref_gate::PrefEpoch::from_record(record))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}
