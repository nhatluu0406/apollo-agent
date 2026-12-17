//! CLI wrapper for [`openai_smoke_setup::provision_profile`].

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "openai-smoke-setup",
    about = "OpenAI Windows smoke profile bootstrap (developer-only)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Provision {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        credential_file: Option<PathBuf>,
        #[arg(long, default_value_t = 1)]
        max_concurrency: i64,
        #[arg(long, default_value_t = 500_000)]
        period_token_cap: i64,
        #[arg(long, default_value_t = 1)]
        period_request_cap: i64,
        #[arg(long)]
        period_cost_micros_usd_cap: Option<i64>,
        #[arg(long)]
        fixture_scope: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Provision {
            data_dir,
            credential_file,
            max_concurrency,
            period_token_cap,
            period_request_cap,
            period_cost_micros_usd_cap,
            fixture_scope,
        } => {
            openai_smoke_setup::provision_profile(
                &data_dir,
                credential_file.as_deref(),
                openai_smoke_setup::ProvisionLimits {
                    max_concurrency,
                    period_token_cap: Some(period_token_cap),
                    period_request_cap: Some(period_request_cap),
                    period_cost_micros_usd_cap,
                },
                fixture_scope.as_deref(),
            )
            .await?;
            println!(
                "provisioned connection={} scope={} profile={} destination={}",
                openai_smoke_setup::CONNECTION,
                openai_smoke_setup::BUDGET_SCOPE,
                openai_smoke_setup::PROFILE,
                openai_smoke_setup::DEST
            );
        }
    }
    Ok(())
}
