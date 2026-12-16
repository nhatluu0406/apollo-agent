//! Developer-only offline TLS replay sidecar for PowerShell smoke orchestration.

#[path = "../../../../crates/service/tests/openai_replay/mod.rs"]
mod openai_replay;

use std::path::PathBuf;

use openai_replay::{Replay, Scenario};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: openai-smoke-replay <state-dir>"),
    );
    std::fs::create_dir_all(&out)?;
    let replay = Replay::start(Scenario::Ok).await;
    std::fs::write(out.join("replay-ca.pem"), &replay.ca_pem)?;
    std::fs::write(out.join("replay.addr"), replay.addr.to_string())?;
    eprintln!(
        "openai-smoke-replay listening on {} (CA written)",
        replay.addr
    );
    tokio::signal::ctrl_c().await?;
    Ok(())
}
