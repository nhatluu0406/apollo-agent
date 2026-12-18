mod logs_dir;
mod pref_gate;
#[cfg(windows)]
mod pref_win;
mod sink;
mod writer;

pub use logs_dir::open_validated_logs_dir;
pub use pref_gate::{
    append_gate_check, decode_pref_bytes, pref_path, try_update_pref_once, update_pref_exclusive,
    with_append_gate, ExclusiveUpdateResult, GateOutcome, PrefEpoch, TEST_APPEND_GATE_HELD,
    TEST_APPEND_STALL_MS,
};
pub use sink::{read_pref_epoch, DiagnosticsSink};
pub use writer::{ensure_logs_dir, FileWriterConfig, JsonlWriter};

#[cfg(windows)]
pub use pref_win::create_new_pref;
