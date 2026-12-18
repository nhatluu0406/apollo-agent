#[cfg(feature = "diag-io-test-hooks")]
mod test_hooks;
#[cfg(windows)]
mod gate_writer;
mod epoch_snapshot;
mod pref_gate;
#[cfg(windows)]
mod pref_win;
mod sink;
mod writer;

#[cfg(all(windows, feature = "diag-io-test-hooks"))]
pub use test_hooks::{BLOCKING_PIPE as TEST_BLOCKING_PIPE, DIAG_TEST_PIPE_NAME, PIPE_IO_PENDING as TEST_PIPE_IO_PENDING};
pub use epoch_snapshot::EpochSnapshot;
pub use pref_gate::{
    append_gate_check, decode_pref_bytes, pref_path, try_update_pref_once, update_pref_exclusive,
    with_append_gate, with_append_gate_on, ExclusiveUpdateResult, GateOutcome, PrefEpoch,
    TEST_APPEND_GATE_HELD, TEST_APPEND_STALL_MS,
};
pub use sink::{read_pref_epoch, DiagnosticsProducer, DiagnosticsSink};
pub use writer::FileWriterConfig;

#[cfg(windows)]
pub use gate_writer::MAX_SLOT_BYTES;
#[cfg(windows)]
pub use pref_win::create_new_pref;