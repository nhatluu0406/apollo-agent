//! `apollo` — portable launcher and native shell. It has no runner commands such as `serve`.
#![windows_subsystem = "windows"]

#[cfg(windows)]
mod dialog;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "apollo", version, about = "Apollo Desktop")]
struct Cli {
    /// Absolute profile root override (development). Portable launches omit this
    /// and use the sibling `data/` directory beside the launcher image.
    #[arg(long = "data-dir", value_name = "PATH")]
    data_dir: Option<PathBuf>,
}

#[cfg(windows)]
fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = apollo_desktop::support::RootClass::for_launch(cli.data_dir.is_some());
    match run(cli.data_dir, root) {
        Ok(code) => ExitCode::from(code as u8),
        Err(error) => {
            report(&serde_json::json!({
                "error": {
                    "code": error.code(),
                    "message": error.message(),
                    "details": error.details(),
                }
            }));
            dialog::show(&error, root);
            ExitCode::from(apollo_desktop::exit_code_for_error(error.code()) as u8)
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    let _ = Cli::parse();
    eprintln!("apollo requires Windows");
    ExitCode::from(3)
}

/// L1–L7. The event loop stays on the main thread, outside the async runtime.
#[cfg(windows)]
fn run(
    data_dir: Option<PathBuf>,
    root: apollo_desktop::support::RootClass,
) -> Result<i32, apollo_desktop::LaunchError> {
    use apollo_desktop::{
        launch, shell, webview2, Bridge, DesktopProfile, LaunchError, LaunchOptions,
    };

    let runtime = tokio::runtime::Runtime::new()
        .map_err(|err| LaunchError::typed("internal_error", err.to_string()))?;
    let mut launched = runtime.block_on(launch(LaunchOptions {
        data_dir,
        ..LaunchOptions::default()
    }))?;
    if let Some(error) = launched.failure() {
        return Err(error);
    }
    let profile = DesktopProfile::acquire(&launched.profile_root)?;
    // Repeated here because the runner start can take seconds and policy can change meanwhile.
    webview2::reject_overrides(profile.user_data_folder())?;
    let version = webview2::ensure_webview2_runtime()?;
    let attach = launched.view();
    let generation = launched
        .observation
        .generation
        .take()
        .ok_or_else(|| LaunchError::typed("internal_error", "attached without a runner"))?;
    profile.emit_diag_attach(generation.g);
    let bridge = Bridge::new(generation)
        .with_launch(
            launched.runner_owned_by_desktop,
            launched.warnings.clone(),
            Some(version.clone()),
        )
        .with_runner(launched.bundle.runner.clone())
        .with_root_class(root);
    let (app, user_data_folder) = shell::open(shell::context(), &profile, bridge)?;
    let _ = launched.detach_runner();
    report(&serde_json::json!({
        "window": "ready",
        "webview2": { "version": version, "user_data_folder": user_data_folder },
        "attach": attach,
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
