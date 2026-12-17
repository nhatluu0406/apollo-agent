//! `apollo-desktop` — portable launcher binary (no Tauri window in D1.1b.1).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "apollo-desktop", version, about = "Apollo Desktop launcher")]
struct Cli {
    /// Absolute profile root override (development). Portable launches omit this
    /// and use the sibling `data/` directory beside the launcher image.
    #[arg(long = "data-dir", value_name = "PATH")]
    data_dir: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = apollo_desktop::run_launcher(cli.data_dir.as_deref()).await;
    ExitCode::from(code as u8)
}
