//! WF1.2 offline: the reviewed report request and exact result link through the native window
//! that `apollo.exe` opens.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "mutation_bridge/report.rs"]
mod report;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(report::ALL)
}

#[cfg(not(windows))]
fn main() {}
