//! Local diagnostics through the production Desktop UI (O1.3): the shared preference switch, the
//! support summary in Settings and before the window, persisted events and CLI stderr, swept with
//! synthetic canaries.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "diagnostics/scenarios.rs"]
mod scenarios;
#[cfg(windows)]
#[path = "production_ui/ui.rs"]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenarios::ALL)
}

#[cfg(not(windows))]
fn main() {}
