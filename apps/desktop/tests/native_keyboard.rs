//! Keyboard input and native dialogs on the focused native window, with the bridge answering.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "keyboard/input.rs"]
mod input;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "keyboard/scenarios.rs"]
mod scenarios;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenarios::ALL)
}

#[cfg(not(windows))]
fn main() {}
