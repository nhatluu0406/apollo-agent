//! FD1.2b: workspace commands (bridge contract 4.8) through the native window and a real runner.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "workspace_bridge/scenarios.rs"]
mod scenarios;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenarios::ALL)
}

#[cfg(not(windows))]
fn main() {}
