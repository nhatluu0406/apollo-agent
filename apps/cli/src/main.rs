use std::path::PathBuf;
use std::process::ExitCode;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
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
    Serve,
    Status,
    Capabilities,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Serve => run_serve(cli.data_dir.as_deref()).await,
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

async fn run_serve(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => return Ok(map_client_error(&err)),
    };
    if let Err(err) = apollo_service::serve_foreground(&root).await {
        return Ok(map_service_error(&err));
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_status(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => return Ok(map_client_error(&err)),
    };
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
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => return Ok(map_client_error(&err)),
    };
    let client = match ApiClient::connect(&root).await {
        Ok(client) => client,
        Err(err) => return Ok(map_client_error(&err)),
    };
    let version = client.negotiated_version();
    let caps = match client.capabilities(version).await {
        Ok(caps) => caps,
        Err(err) => return Ok(map_client_error(&err)),
    };
    println!("{}", serde_json::to_string(&caps)?);
    Ok(ExitCode::SUCCESS)
}

fn map_client_error(err: &apollo_client::ClientError) -> ExitCode {
    eprintln!("{}: {}", err.code(), redact(&err.message()));
    match err.code() {
        "invalid_request" => ExitCode::from(2),
        "profile_locked"
        | "profile_acl_unsafe"
        | "profile_path_reparse_point"
        | "profile_owner_mismatch"
        | "profile_identity_missing"
        | "profile_path_missing"
        | "discovery_unreadable"
        | "transport_interrupted"
        | "service_unavailable" => ExitCode::from(3),
        "invalid_credential"
        | "instance_mismatch"
        | "invalid_host"
        | "origin_not_allowed"
        | "protocol_major_incompatible"
        | "protocol_minor_unsupported" => ExitCode::from(4),
        _ => ExitCode::from(3),
    }
}

fn map_service_error(err: &anyhow::Error) -> ExitCode {
    let text = err.to_string();
    eprintln!("{}", redact(&text));
    if text.contains("invalid_request") {
        ExitCode::from(2)
    } else {
        ExitCode::from(3)
    }
}

fn redact(message: &str) -> String {
    message
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c.is_whitespace() {
                c
            } else {
                '_'
            }
        })
        .collect()
}
