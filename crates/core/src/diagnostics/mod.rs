mod event;
mod pref;

pub use event::{DiagComponent, DiagEvent, DiagEventName, DiagFields};
pub use pref::{PrefDecodeError, PrefRecord, PrefState, PrefWriter, PREF_RECORD_LEN};

pub const META_DIAG_PREF_CREATED: &str = "diagnostics_pref_created";
