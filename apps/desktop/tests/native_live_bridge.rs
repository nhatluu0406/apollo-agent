//! V5 and the polling rules, through the native window and its live engine.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "live_bridge/scenarios.rs"]
mod scenarios;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenarios::ALL)
}

#[cfg(not(windows))]
fn main() {}
