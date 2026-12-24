//! J1 and J2 through the production Desktop UI: Home, the scoped picker, one submit, the exact
//! attempt route, draft reload, the explicit replay of a lost response, the verified outcome and
//! the one decision that Chat and the Inbox share. Settings, Projects revokes a note (J6). J3 and J5 cover Stop, explicit Retry and a
//! runner that goes away and returns. The results suite opens exact reports and evidence (J1, J4 and
//! J6). The history suite covers Activity and the command palette. The report suite runs the WF1.2
//! reviewed report journey with fixture step adapters.

#[cfg(windows)]
mod common;
#[cfg(windows)]
#[path = "goal/controls.rs"]
mod controls;
#[cfg(windows)]
#[path = "goal/decisions.rs"]
mod decisions;
#[cfg(windows)]
#[path = "goal/history.rs"]
mod history;
#[cfg(windows)]
#[path = "read_bridge/page.rs"]
mod page;
#[cfg(windows)]
#[path = "goal/report.rs"]
mod report;
#[cfg(windows)]
#[path = "goal/results.rs"]
mod results;
#[cfg(windows)]
#[path = "goal/revocation.rs"]
mod revocation;
#[cfg(windows)]
#[path = "goal/scenarios.rs"]
mod scenarios;
#[cfg(windows)]
#[path = "production_ui/ui.rs"]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    // In the runner child of the J5 scenario this serves until the process is killed.
    controls::serve_fixture_runner();
    page::main(
        &[
            scenarios::ALL,
            decisions::ALL,
            controls::ALL,
            results::ALL,
            history::ALL,
            revocation::ALL,
            report::ALL,
        ]
        .concat(),
    )
}

#[cfg(not(windows))]
fn main() {}
