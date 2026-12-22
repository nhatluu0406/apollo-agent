//! Core fixture scenes through the shipping renderer (D2.2): the production Desktop UI attached to
//! the TLS fixture runner, which answers each scene from a table. The fixture data stays in this
//! test target. `scripts/frontend_verify.py` checks that none of it reaches the shipped bundle.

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
#[cfg(windows)]
#[path = "fixture/scenes.rs"]
mod scenes;
#[cfg(windows)]
#[path = "production_ui/ui.rs"]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    page::main(scenes::ALL)
}

#[cfg(not(windows))]
fn main() {}
