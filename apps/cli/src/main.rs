use std::path::PathBuf;
use std::process::ExitCode;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_core::protocol::PROTOCOL_VERSION;
use clap::{Parser, Subcommand};
#[derive(Parser)]
#[command(name = "apollo", version, about = "Apollo v1 CLI")]
struct Cli {
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Serve {
        #[arg(long)]
        data_dir: PathBuf,
    },
    Status,
    Capabilities,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Serve { data_dir } => run_serve(&data_dir).await,
        Commands::Status => run_status(cli.data_dir.as_deref()).await,
        Commands::Capabilities => run_capabilities(cli.data_dir.as_deref()).await,
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(10)
        }
    }
}

async fn run_serve(data_dir: &std::path::Path) -> anyhow::Result<ExitCode> {
    apollo_service::serve_foreground(data_dir).await?;
    Ok(ExitCode::SUCCESS)
}

async fn run_status(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let root = profile::resolve_data_root(data_dir)?;
    let client = match ApiClient::connect(&root).await {
        Ok(client) => client,
        Err(err) => return Ok(map_client_error(&err)),
    };
    let status = match client.status().await {
        Ok(status) => status,
        Err(err) => return Ok(map_client_error(&err)),
    };
    println!("{}", serde_json::to_string(&status)?);
    Ok(ExitCode::SUCCESS)
}

async fn run_capabilities(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let root = profile::resolve_data_root(data_dir)?;
    let client = match ApiClient::connect(&root).await {
        Ok(client) => client,
        Err(err) => return Ok(map_client_error(&err)),
    };
    let caps = match client.capabilities(PROTOCOL_VERSION).await {
        Ok(caps) => caps,
        Err(err) => return Ok(map_client_error(&err)),
    };
    println!("{}", serde_json::to_string(&caps)?);
    Ok(ExitCode::SUCCESS)
}

fn map_client_error(err: &apollo_client::ClientError) -> ExitCode {
    let text = err.to_string();
    if text.contains("protocol_")
        || text.contains("invalid_credential")
        || text.contains("instance_mismatch")
    {
        ExitCode::from(4)
    } else if text.contains("profile_") || text.contains("discovery") || text.contains("transport")
    {
        ExitCode::from(3)
    } else {
        ExitCode::from(2)
    }
}
