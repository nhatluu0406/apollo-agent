//! `apollo-desktop` — portable launcher and native shell.
#![windows_subsystem = "windows"]

#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod shell;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "apollo-desktop", version, about = "Apollo Desktop")]
struct Cli {
    /// Absolute profile root override (development). Portable launches omit this
    /// and use the sibling `data/` directory beside the launcher image.
    #[arg(long = "data-dir", value_name = "PATH")]
    data_dir: Option<PathBuf>,
}

#[cfg(windows)]
fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.data_dir) {
        Ok(code) => ExitCode::from(code as u8),
        Err(error) => {
            report(&serde_json::json!({
                "error": {
                    "code": error.code(),
                    "message": error.message(),
                    "details": error.details(),
                }
            }));
            dialog::show(&error);
            ExitCode::from(apollo_desktop::exit_code_for_error(error.code()) as u8)
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    let _ = Cli::parse();
    eprintln!("apollo-desktop requires Windows");
    ExitCode::from(3)
}

/// L1–L7. The event loop stays on the main thread, outside the async runtime.
#[cfg(windows)]
fn run(data_dir: Option<PathBuf>) -> Result<i32, apollo_desktop::LaunchError> {
    use apollo_desktop::{launch, webview2, DesktopProfile, LaunchError, LaunchOptions};

    let runtime = tokio::runtime::Runtime::new()
        .map_err(|err| LaunchError::typed("internal_error", err.to_string()))?;
    let launched = runtime.block_on(launch(LaunchOptions {
        data_dir,
        ..LaunchOptions::default()
    }))?;
    if let Some(error) = launched.failure() {
        return Err(error);
    }
    let profile = DesktopProfile::acquire(&launched.profile_root)?;
    // Repeated here because the runner start can take seconds and policy can change meanwhile.
    webview2::reject_conflicting_override(profile.user_data_folder())?;
    let version = webview2::ensure_webview2_runtime()?;
    let (app, user_data_folder) = shell::open(&profile)?;
    report(&serde_json::json!({
        "window": "ready",
        "webview2": { "version": version, "user_data_folder": user_data_folder },
        "attach": launched.detach_runner(),
    }));
    let code = app.run_return(|_, _| {});
    drop(profile);
    Ok(code)
}

/// One display-safe JSON line for whoever started the process. A closed stdout is not an error.
#[cfg(windows)]
fn report(record: &serde_json::Value) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{record}");
}
