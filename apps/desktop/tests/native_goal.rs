//! J1 submission through the production Desktop UI: Home, the scoped picker, one submit, the exact
//! attempt route, draft reload and the explicit replay of a lost response.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "goal/scenarios.rs"]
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
