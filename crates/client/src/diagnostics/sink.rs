//! Bounded diagnostics file sink (one dedicated thread per process).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use apollo_core::diagnostics::DiagEvent;

use super::pref_gate::{pref_path, PrefEpoch};
use super::writer::FileWriterConfig;

const QUEUE_CAP: usize = 256;

enum EpochBinding {
    Exact(PrefEpoch),
    /// Worker reads On inside the append gate (bootstrap; generation matched at write time).
    WorkerFence,
}

struct QueuedRecord {
    line: Vec<u8>,
    epoch: EpochBinding,
}

pub struct DiagnosticsSink {
    tx: Option<SyncSender<QueuedRecord>>,
    stopping: Arc<AtomicBool>,
    disabled: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DiagnosticsSink {
    pub fn start(
        data_root: PathBuf,
        writer_config: FileWriterConfig,
        runner_may_create_logs: bool,
    ) -> Option<Self> {
        let (tx, rx) = sync_channel(QUEUE_CAP);
        let stopping = Arc::new(AtomicBool::new(false));
        let stopping_worker = stopping.clone();
        let disabled = Arc::new(AtomicBool::new(false));
        let disabled_worker = disabled.clone();
        let pref = pref_path(&data_root);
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
                )
            })
            .ok()?;
        Some(Self {
            tx: Some(tx),
            disabled,
            stopping,
            join: Some(join),
        })
    }

    pub fn try_emit(&self, epoch: PrefEpoch, event: &DiagEvent) {
        self.enqueue(epoch, event, EpochBinding::Exact(epoch));
    }

    /// Queue a bootstrap event without reading `diagnostics.pref` on the caller thread.
    /// Queue bootstrap/attach diagnostics without reading `diagnostics.pref` on the caller thread.
    pub fn try_emit_worker_fence(&self, event: &DiagEvent) {
        self.enqueue(
            PrefEpoch {
                state: apollo_core::diagnostics::PrefState::Off,
                updated_utc_secs: 0,
                generation: 0,
            },
            event,
            EpochBinding::WorkerFence,
        );
    }

    fn enqueue(&self, epoch: PrefEpoch, event: &DiagEvent, binding: EpochBinding) {
        if self.stopping.load(Ordering::SeqCst) || self.disabled.load(Ordering::Relaxed) {
            return;
        }
        if !epoch.allows_append() && matches!(binding, EpochBinding::Exact(_)) {
            return;
        }
        let Ok(line) = event.encode_line() else {
            return;
        };
        let record = QueuedRecord {
            line,
            epoch: binding,
        };
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(record);
        }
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

#[cfg(windows)]
fn worker_loop(
    rx: std::sync::mpsc::Receiver<QueuedRecord>,
    pref_path: PathBuf,
    data_root: PathBuf,
    writer_config: FileWriterConfig,
    runner_may_create_logs: bool,
    stopping: Arc<AtomicBool>,
    disabled: Arc<AtomicBool>,
) {
    use super::gate_writer::{GateWriteError, GatedFileWriter};

    let mut writer = GatedFileWriter::new(data_root, writer_config, runner_may_create_logs);
    loop {
        match rx.recv() {
            Ok(record) => {
                if stopping.load(Ordering::SeqCst) {
                    continue;
                }
                let gate = match record.epoch {
                    EpochBinding::Exact(epoch) => {
                        if disabled.load(Ordering::Relaxed) || !epoch.allows_append() {
                            continue;
                        }
                        super::pref_gate::with_append_gate(&pref_path, epoch, || {
                            writer.append_line(&record.line, &stopping)
                        })
                    }
                    EpochBinding::WorkerFence => {
                        super::pref_gate::with_append_gate_on(&pref_path, |_epoch| {
                            if disabled.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            writer.append_line(&record.line, &stopping)
                        })
                    }
                };
                match gate {
                    Ok(Some(Err(GateWriteError::Stopping | GateWriteError::OperationAborted))) => {
                        writer.close_active_slot();
                    }
                    Ok(Some(Err(GateWriteError::SlotUnsafe | GateWriteError::Io(_)))) | Err(_) => {
                        disabled.store(true, Ordering::Relaxed);
                        writer.close_active_slot();
                    }
                    Ok(None) => writer.close_active_slot(),
                    Ok(Some(Ok(()))) => {}
                }
            }
            Err(_) => {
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
) {
    while rx.recv().is_ok() {}
}

pub fn read_pref_epoch(path: &Path) -> Option<PrefEpoch> {
    #[cfg(windows)]
    {
        use crate::profile::win::HandleGuard;

        let handle = super::pref_win::open_pref_read_gate(path).ok()?;
        let _g = HandleGuard(handle);
        let record = super::pref_win::read_pref_handle(handle).ok()?;
        return Some(super::pref_gate::PrefEpoch::from_record(record));
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}
