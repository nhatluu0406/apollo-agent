#[cfg(windows)]
mod gate_writer;
mod pref_gate;
#[cfg(windows)]
mod pref_win;
mod sink;
mod writer;

#[cfg(windows)]
pub use gate_writer::{DIAG_TEST_PIPE_NAME, TEST_BLOCKING_PIPE, TEST_PIPE_IO_PENDING};
pub use pref_gate::{
    append_gate_check, decode_pref_bytes, pref_path, try_update_pref_once, update_pref_exclusive,
    with_append_gate, with_append_gate_on, ExclusiveUpdateResult, GateOutcome, PrefEpoch,
    TEST_APPEND_GATE_HELD, TEST_APPEND_STALL_MS,
};
pub use sink::{read_pref_epoch, DiagnosticsSink};
pub use writer::FileWriterConfig;

#[cfg(windows)]
pub use gate_writer::MAX_SLOT_BYTES;
#[cfg(windows)]
pub use pref_win::create_new_pref;
