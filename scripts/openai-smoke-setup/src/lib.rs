//! OpenAI Windows smoke profile bootstrap (budget, connection, optional credential).

use std::path::Path;

use apollo_core::execution::AdapterKind;
use apollo_core::runs::RunError;
use apollo_service::bootstrap::start_service;
use apollo_service::credentials::install_connection_credential;
use apollo_service::store::exec::ProfileInput;
use apollo_service::store::StateStore;
use zeroize::Zeroize;

pub const DEST: &str = "openai.api.responses";
pub const CONNECTION: &str = "openai-main";
pub const BUDGET_SCOPE: &str = "openai-scope";
pub const PROFILE: &str = "openai";
pub const MODEL: &str = "gpt-5.4-mini-2026-03-17";
pub const PROJECT: &str = "release-docs";
pub const SRC_V1: &str = "src_v1";
pub const SRC_V2: &str = "src_v2";

#[derive(Debug, Clone, Copy)]
pub struct ProvisionLimits {
    pub max_concurrency: i64,
    pub period_token_cap: Option<i64>,
    pub period_request_cap: Option<i64>,
    pub period_cost_micros_usd_cap: Option<i64>,
}

impl Default for ProvisionLimits {
    fn default() -> Self {
        Self {
            max_concurrency: 1,
            period_token_cap: Some(500_000),
            period_request_cap: Some(1),
            period_cost_micros_usd_cap: None,
        }
    }
}

struct ZeroizingSecret(Option<String>);

impl Drop for ZeroizingSecret {
    fn drop(&mut self) {
        if let Some(ref mut s) = self.0 {
            s.zeroize();
        }
    }
}

fn trim_ascii_whitespace_in_place(bytes: &mut Vec<u8>) {
    while bytes.last().is_some_and(|b| b.is_ascii_whitespace()) {
        bytes.pop();
    }
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    if start > 0 {
        bytes.drain(0..start);
    }
}

fn read_secret_file(path: &Path) -> anyhow::Result<String> {
    let mut bytes = std::fs::read(path)?;
    trim_ascii_whitespace_in_place(&mut bytes);
    if bytes.is_empty() {
        bytes.zeroize();
        anyhow::bail!("credential file is empty");
    }
    match String::from_utf8(bytes) {
        Ok(secret) => Ok(secret),
        Err(err) => {
            let mut raw = err.into_bytes();
            raw.zeroize();
            anyhow::bail!("credential file not utf-8");
        }
    }
}

/// Writes execution + optional fixture rows while the caller owns the store.
pub fn provision_store(
    store: &StateStore,
    data_root: &Path,
    limits: ProvisionLimits,
    fixture_scope: Option<&Path>,
    credential: Option<&str>,
    include_profile: bool,
) -> Result<(), RunError> {
    store.exec_put_budget_scope(
        BUDGET_SCOPE,
        limits.max_concurrency,
        limits.period_token_cap,
        limits.period_cost_micros_usd_cap,
        limits.period_request_cap,
    )?;
    store.exec_put_connection(CONNECTION, DEST, BUDGET_SCOPE, false)?;
    if include_profile {
        let mut input = ProfileInput::new(PROFILE, AdapterKind::CloudOpenai);
        input.connection_id = Some(CONNECTION.to_string());
        input.requested_model = Some(MODEL.to_string());
        input.bounds.timeout_ms = 30_000;
        input.bounds.max_output_tokens = Some(4096);
        store.exec_put_profile(&input)?;
    }
    if let Some(scope) = fixture_scope {
        store
            .register_fixture_project_with_scope(PROJECT, scope)
            .map_err(|e| RunError::Internal(e.to_string()))?;
        for (id, file) in [(SRC_V1, "v1.md"), (SRC_V2, "v2.md")] {
            store
                .register_fixture_source(PROJECT, id, Some(file))
                .map_err(|e| RunError::Internal(e.to_string()))?;
        }
    }
    if let Some(secret) = credential {
        install_connection_credential(store, data_root, CONNECTION, secret)?;
    }
    Ok(())
}

pub async fn provision_profile(
    data_dir: &Path,
    credential_file: Option<&Path>,
    limits: ProvisionLimits,
    fixture_scope: Option<&Path>,
) -> anyhow::Result<()> {
    let secret = ZeroizingSecret(credential_file.map(read_secret_file).transpose()?);
    let svc = start_service(data_dir).await?;
    let result = provision_store(
        &svc.store,
        data_dir,
        limits,
        fixture_scope,
        secret.0.as_deref(),
        true,
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()));
    let shutdown = svc.shutdown().await;
    result?;
    shutdown?;
    Ok(())
}
