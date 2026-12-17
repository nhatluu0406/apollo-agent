//! Apollo Desktop launcher library: portable runner attach/start, the Desktop-owned profile
//! entries and the WebView2 data boundary. The binary owns the Tauri window.

pub mod attach;
pub mod error;
pub mod launch;
pub mod paths;
pub mod spawn;

#[cfg(windows)]
pub mod profile;
#[cfg(windows)]
pub mod webview2;

pub use attach::{AttachGeneration, AttachObservation, AttachView};
pub use error::{AttachState, LaunchError};
pub use launch::{exit_code_for_error, launch, LaunchOptions, LaunchResult};
pub use paths::BundlePaths;
#[cfg(windows)]
pub use profile::DesktopProfile;
