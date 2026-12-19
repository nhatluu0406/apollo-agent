//! Apollo Desktop launcher library: portable runner attach/start, the Desktop-owned profile
//! entries, the WebView2 data boundary, the native window and its typed bridge.

pub mod attach;
pub mod error;
pub mod launch;
pub mod paths;
pub mod poll;
pub mod spawn;
pub mod support;

#[cfg(windows)]
pub mod bridge;
#[cfg(windows)]
pub mod diagnostics;
#[cfg(windows)]
pub mod profile;
#[cfg(windows)]
pub mod shell;
#[cfg(windows)]
pub mod webview2;

pub use attach::{AttachGeneration, AttachObservation, AttachView};
#[cfg(windows)]
pub use bridge::Bridge;
pub use error::{AttachState, LaunchError};
pub use launch::{exit_code_for_error, launch, LaunchOptions, LaunchResult};
pub use paths::BundlePaths;
#[cfg(windows)]
pub use profile::DesktopProfile;
