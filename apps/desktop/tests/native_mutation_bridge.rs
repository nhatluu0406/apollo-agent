//! V6 and the mutation part of V11, through the native window that `apollo-desktop.exe` opens.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "mutation_bridge/scenarios.rs"]
mod scenarios;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenarios::ALL)
}

#[cfg(not(windows))]
fn main() {}
