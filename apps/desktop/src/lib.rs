//! Apollo Desktop launcher library (D1.1b.1 — portable runner attach/start).
//!
//! No Tauri window, WebView2 UDF, or `desktop.lock` in this slice.

pub mod attach;
pub mod error;
pub mod launch;
pub mod paths;
pub mod spawn;

#[cfg(windows)]
pub mod webview2;

pub use attach::{AttachGeneration, AttachObservation, AttachView};
pub use error::{AttachState, LaunchError};
pub use launch::{launch, run_launcher, LaunchOptions, LaunchResult};
pub use paths::BundlePaths;
