//! Settings through the production Desktop UI: persisted preferences, runner Stop and Start, and
//! the disconnected, incompatible and profile error states.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "settings/scenarios.rs"]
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
