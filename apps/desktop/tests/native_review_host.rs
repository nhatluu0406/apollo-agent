//! D2.8a review host: the workspace, Files and surface-group stand-ins in one window of the
//! production renderer. `scripts/review_host.py` records provenance around it. See
//! `fixture/review.rs`.

#[cfg(windows)]
#[path = "a11y/cdp.rs"]
mod cdp;
#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/netlog.rs"]
mod netlog;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
// The other scenes of the file are not registered here, so their functions go unused.
#[cfg(windows)]
#[allow(dead_code)]
#[path = "fixture/scenes.rs"]
mod scenes;
#[cfg(windows)]
#[path = "production_ui/ui.rs"]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenes::review::ALL)
}

#[cfg(not(windows))]
fn main() {}
