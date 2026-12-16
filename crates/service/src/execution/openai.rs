//! `cloud:openai` execution adapter: the C5.2 Responses request and fail-closed parser over the
//! service-owned HTTPS transport, with the credential the executor resolved for the attempt's
//! pinned connection.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, CostRates,
    MeasurementStatus, ProfileBounds, RequiredControls, ResolvedIdentity, SignInState,
    UsageAmounts, UsageObservation,
};
use apollo_core::runs::RunError;
use hyper::StatusCode;
use uuid::Uuid;

use super::{
    binding_fingerprint, DispatchError, DispatchGate, DispatchGateRequest, DispatchOutput,
    DispatchRequest, ExecutionAdapter, ProbeInput, ProbeObservation,
};
use crate::provider::https::{post_responses, HttpsTarget, TransportError, CONNECT_TIMEOUT};
use crate::provider::{
    build_request_body_bounded, parse_response_with_evidence, ProviderError, ResponseUsage,
    ADAPTER_ID, DEFAULT_MAX_RESPONSE_BYTES, MAX_REQUEST_OUTPUT_TOKENS,
    PINNED_OPENAI_MODEL_SNAPSHOT, PINNED_OPENAI_RESPONSES_ENDPOINT,
};

/// Apollo's implementation version of the adapter recorded as `adapter_version`.
pub const ADAPTER_VERSION: &str = "api:openai-responses/1";
/// Operator-declared estimate rates, `<input>:<output>` micro-USD per million tokens.
pub const COST_RATES_ENV: &str = "APOLLO_OPENAI_COST_RATES";
/// Test-only loopback replay address. Only `qualification-fixture` builds read it.
#[cfg(feature = "qualification-fixture")]
pub const REPLAY_ADDR_ENV: &str = "APOLLO_OPENAI_QUALIFICATION_REPLAY_ADDR";
/// Test-only PEM file of replay trust roots. Only `qualification-fixture` builds read it.
#[cfg(feature = "qualification-fixture")]
pub const REPLAY_CA_ENV: &str = "APOLLO_OPENAI_QUALIFICATION_REPLAY_CA";

/// OpenAI Responses API minimum documented for `max_output_tokens`.
pub const MIN_OPENAI_MAX_OUTPUT_TOKENS: i64 = 16;

const CANCEL_POLL: Duration = Duration::from_millis(15);

/// Rejects explicit `cloud:openai` profile bounds below the Responses API minimum.
pub fn validate_openai_profile_bounds(
    adapter_kind: AdapterKind,
    bounds: &ProfileBounds,
) -> Result<(), RunError> {
    if adapter_kind != AdapterKind::CloudOpenai {
        return Ok(());
    }
    if let Some(v) = bounds.max_output_tokens {
        if v < MIN_OPENAI_MAX_OUTPUT_TOKENS {
            return Err(RunError::InvalidRequest(format!(
                "max_output_tokens must be in {MIN_OPENAI_MAX_OUTPUT_TOKENS}..=1000000 for cloud:openai profiles"
            )));
        }
    }
    Ok(())
}

/// Whether a stored profile may admit or dispatch without raising the per-attempt output limit.
pub fn openai_profile_bounds_supported(adapter_kind: AdapterKind, bounds: &ProfileBounds) -> bool {
    adapter_kind != AdapterKind::CloudOpenai
        || bounds
            .max_output_tokens
            .is_none_or(|v| v >= MIN_OPENAI_MAX_OUTPUT_TOKENS)
}

#[derive(Debug, Clone)]
pub struct OpenAiHttpsConfig {
    /// `Err` holds the diagnostic for an unusable configuration; the adapter is then unavailable.
    target: Result<HttpsTarget, &'static str>,
    cost_rates: Option<CostRates>,
    max_response_bytes: usize,
}

impl OpenAiHttpsConfig {
    pub fn production(cost_rates: Option<CostRates>) -> Self {
        Self {
            target: Ok(HttpsTarget::production()),
            cost_rates,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    pub fn from_env() -> Self {
        Self {
            target: target_from_env(),
            cost_rates: std::env::var(COST_RATES_ENV)
                .ok()
                .and_then(|raw| parse_cost_rates(&raw)),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    /// Test-only loopback replay with its own trust roots. The TLS name stays pinned.
    #[cfg(feature = "qualification-fixture")]
    pub fn qualification_replay(
        addr: std::net::SocketAddr,
        ca_pem: &[u8],
        cost_rates: Option<CostRates>,
    ) -> Self {
        Self {
            target: HttpsTarget::qualification_replay(addr, ca_pem),
            cost_rates,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    fn config_fingerprint(&self) -> String {
        let target = match &self.target {
            Ok(target) => target.description().to_string(),
            Err(diagnostic) => format!("unavailable:{diagnostic}"),
        };
        let rates = self
            .cost_rates
            .map(|r| format!("{}:{}", r.input_micros_per_mtok, r.output_micros_per_mtok))
            .unwrap_or_else(|| "-".to_string());
        apollo_core::sources::sha256_hex(
            format!(
                "{PINNED_OPENAI_RESPONSES_ENDPOINT}|{PINNED_OPENAI_MODEL_SNAPSHOT}|{target}|{rates}|{}",
                self.max_response_bytes
            )
            .as_bytes(),
        )
    }
}

#[cfg(feature = "qualification-fixture")]
fn target_from_env() -> Result<HttpsTarget, &'static str> {
    let addr = std::env::var(REPLAY_ADDR_ENV)
        .ok()
        .filter(|v| !v.is_empty());
    let ca = std::env::var_os(REPLAY_CA_ENV).filter(|v| !v.is_empty());
    match (addr, ca) {
        (None, None) => Ok(HttpsTarget::production()),
        (Some(addr), Some(ca)) => {
            let addr = addr
                .parse::<std::net::SocketAddr>()
                .map_err(|_| "replay_addr_invalid")?;
            let pem = std::fs::read(ca).map_err(|_| "replay_ca_unreadable")?;
            HttpsTarget::qualification_replay(addr, &pem)
        }
        _ => Err("replay_config_incomplete"),
    }
}

#[cfg(not(feature = "qualification-fixture"))]
fn target_from_env() -> Result<HttpsTarget, &'static str> {
    Ok(HttpsTarget::production())
}

fn parse_cost_rates(raw: &str) -> Option<CostRates> {
    let (input, output) = raw.trim().split_once(':')?;
    let input = input.trim().parse::<i64>().ok().filter(|v| *v >= 0)?;
    let output = output.trim().parse::<i64>().ok().filter(|v| *v >= 0)?;
    Some(CostRates {
        input_micros_per_mtok: input,
        output_micros_per_mtok: output,
    })
}

pub struct OpenAiHttpsAdapter {
    config: OpenAiHttpsConfig,
}

impl OpenAiHttpsAdapter {
    pub fn new(config: OpenAiHttpsConfig) -> Self {
        Self { config }
    }

    pub fn from_env() -> Self {
        Self::new(OpenAiHttpsConfig::from_env())
    }

    fn readiness_fingerprint(&self) -> String {
        binding_fingerprint(
            None,
            Some(ADAPTER_VERSION),
            Some(&self.config.config_fingerprint()),
        )
    }
}

fn profile_supported(profile: &super::ProfileRecord) -> bool {
    profile.destination_id == AdapterKind::CloudOpenai.canonical_destination()
        && profile.requested_model.as_deref() == Some(PINNED_OPENAI_MODEL_SNAPSHOT)
        && profile.tool_policy == "disabled"
        && profile.connection_id.is_some()
}

enum Exchange {
    Cancelled,
    TimedOut,
    Done(Result<crate::provider::https::HttpsResponse, TransportError>),
}

impl ExecutionAdapter for OpenAiHttpsAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        AdapterKind::CloudOpenai
    }

    fn requires_credential(&self) -> bool {
        true
    }

    fn probe(&self, input: &ProbeInput) -> ProbeObservation {
        let capability_state = match &self.config.target {
            Err(_) => CapabilityState::NotInstalled,
            Ok(_) if !profile_supported(&input.profile) => CapabilityState::UnsupportedVersion,
            Ok(_) => CapabilityState::Ready,
        };
        ProbeObservation {
            adapter_version: Some(ADAPTER_VERSION.to_string()),
            executable_path_hash: None,
            config_fingerprint: Some(self.config.config_fingerprint()),
            account_identity: AccountIdentity::unknown(),
            capability_state,
            sign_in_state: if input.credential_configured {
                SignInState::SignedIn
            } else {
                SignInState::NotSignedIn
            },
            required_controls: RequiredControls {
                non_interactive: ControlVerification::Verified,
                structured_output: ControlVerification::Verified,
                tool_disable_verified: ControlVerification::Verified,
                skill_disable_verified: ControlVerification::NotApplicable,
                process_tree_kill_verified: ControlVerification::NotApplicable,
                sign_in_probe_readonly: ControlVerification::Verified,
            },
            unknown_fields: vec!["account_identity".to_string()],
            cost_rates: self.config.cost_rates,
        }
    }

    fn verify_dispatch_gate(
        &self,
        request: &DispatchGateRequest<'_>,
    ) -> Result<DispatchGate, &'static str> {
        if self.config.target.is_err() || !profile_supported(request.profile) {
            return Err("capability_unavailable");
        }
        if self.readiness_fingerprint() != request.pinned_readiness_fingerprint {
            return Err("readiness_stale");
        }
        if !openai_profile_bounds_supported(request.profile.adapter_kind, &request.profile.bounds) {
            return Err("capability_unavailable");
        }
        Ok(Box::new(()))
    }

    #[allow(clippy::result_large_err)]
    fn execute(
        &self,
        request: &DispatchRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<DispatchOutput, DispatchError> {
        let run_id = request.run_id;
        let Some(credential) = request.credential else {
            return Err(DispatchError::Refused {
                reason: "not_signed_in",
            });
        };
        let Ok(target) = self.config.target.clone() else {
            return Err(DispatchError::Refused {
                reason: "capability_unavailable",
            });
        };
        let max_output_tokens = match request.profile.bounds.max_output_tokens {
            None => MAX_REQUEST_OUTPUT_TOKENS,
            Some(v) if v < MIN_OPENAI_MAX_OUTPUT_TOKENS => {
                return Err(DispatchError::Refused {
                    reason: "capability_unavailable",
                });
            }
            Some(v) => v.min(i64::from(MAX_REQUEST_OUTPUT_TOKENS)) as u32,
        };
        let Ok(body) = build_request_body_bounded(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            request.goal,
            request.inputs[0],
            request.inputs[1],
            max_output_tokens,
        ) else {
            return Err(DispatchError::Refused {
                reason: "internal_error",
            });
        };
        if cancel() {
            return Err(DispatchError::Cancelled { usage: None });
        }

        let started = AtomicBool::new(false);
        let now = tokio::time::Instant::now();
        let deadline = now + request.timeout;
        let connect_deadline = (now + CONNECT_TIMEOUT).min(deadline);
        let max_bytes = self.config.max_response_bytes;
        let exchange = block_on(async {
            let send = post_responses(
                &target,
                credential.expose_secret(),
                body,
                connect_deadline,
                max_bytes,
                &started,
            );
            tokio::select! {
                biased;
                _ = wait_cancel(cancel) => Exchange::Cancelled,
                res = tokio::time::timeout_at(deadline, send) => match res {
                    Ok(done) => Exchange::Done(done),
                    Err(_) => Exchange::TimedOut,
                },
            }
        });
        let sent = started.load(Ordering::SeqCst);
        let partial_identity = || resolved_identity(request, None);

        let response = match exchange {
            Exchange::Cancelled => {
                log_failure(run_id, "stop_requested", "stop_requested");
                return Err(DispatchError::Cancelled { usage: None });
            }
            Exchange::TimedOut
            | Exchange::Done(Err(TransportError::NotSent("connect_timeout")))
                if !sent =>
            {
                log_failure(run_id, "execution_timeout", "connect_timeout");
                return Err(DispatchError::Refused {
                    reason: "execution_timeout",
                });
            }
            Exchange::TimedOut => {
                log_failure(run_id, "execution_timeout", "timeout");
                return Err(DispatchError::Failed {
                    reason: "execution_timeout",
                    usage: None,
                    resolved: Some(partial_identity()),
                });
            }
            Exchange::Done(Err(TransportError::NotSent(category))) => {
                log_failure(run_id, "provider_error", category);
                return Err(DispatchError::Refused {
                    reason: "provider_error",
                });
            }
            Exchange::Done(Err(TransportError::Sent(category))) => {
                log_failure(run_id, "provider_error", category);
                return Err(DispatchError::Failed {
                    reason: "provider_error",
                    usage: None,
                    resolved: Some(partial_identity()),
                });
            }
            Exchange::Done(Err(TransportError::ResponseTooLarge)) => {
                log_failure(run_id, "output_invalid", "response_too_large");
                return Err(DispatchError::Failed {
                    reason: "output_invalid",
                    usage: None,
                    resolved: Some(partial_identity()),
                });
            }
            Exchange::Done(Ok(response)) => response,
        };

        if response.status != StatusCode::OK {
            log_failure(run_id, "provider_error", status_category(response.status));
            return Err(DispatchError::Failed {
                reason: "provider_error",
                usage: None,
                resolved: Some(partial_identity()),
            });
        }

        let (evidence, staged) = parse_response_with_evidence(
            PINNED_OPENAI_MODEL_SNAPSHOT,
            request.goal,
            request.inputs[0],
            request.inputs[1],
            &response.body,
        );
        let evidence = evidence.unwrap_or_default();
        let usage = usage_observation(evidence.usage.as_ref(), self.config.cost_rates);
        let resolved = resolved_identity(request, evidence.model.clone());
        let staged = match staged {
            Ok(staged) => staged,
            Err(err) => {
                let reason = match err {
                    ProviderError::InvalidOutput("unexpected_output_item_type") => {
                        "tool_call_rejected"
                    }
                    _ => "output_invalid",
                };
                log_failure(run_id, reason, err.diagnostic_category());
                return Err(DispatchError::Failed {
                    reason,
                    usage: Some(usage),
                    resolved: Some(resolved),
                });
            }
        };
        if cancel() {
            return Err(DispatchError::Cancelled { usage: Some(usage) });
        }
        Ok(DispatchOutput {
            staged,
            resolved,
            usage,
            provider_request_id: evidence.id,
            working_dir_isolated: ControlVerification::NotApplicable,
            env_minimized: ControlVerification::NotApplicable,
        })
    }

    /// No socket outlives the attempt or the process that opened it.
    fn confirm_absent(&self, _run_id: Uuid) -> bool {
        true
    }

    fn confirm_unresolved_absent(&self, _run_id: Uuid) -> bool {
        true
    }
}

/// Runs the exchange on the executor's blocking thread.
fn block_on<F: Future>(fut: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle.block_on(fut),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build transport runtime")
            .block_on(fut),
    }
}

async fn wait_cancel(cancel: &dyn Fn() -> bool) {
    while !cancel() {
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

fn resolved_identity(request: &DispatchRequest<'_>, model: Option<String>) -> ResolvedIdentity {
    // The dated snapshot is the version; anything else stays unknown.
    let model_version = model
        .as_deref()
        .filter(|m| *m == PINNED_OPENAI_MODEL_SNAPSHOT)
        .map(str::to_string);
    ResolvedIdentity::from_evidence(
        AdapterKind::CloudOpenai,
        request.profile.destination_id.as_str(),
        Some(ADAPTER_VERSION.to_string()),
        Some(PINNED_OPENAI_RESPONSES_ENDPOINT.to_string()),
        model,
        model_version,
    )
}

fn usage_observation(usage: Option<&ResponseUsage>, rates: Option<CostRates>) -> UsageObservation {
    let Some(usage) = usage else {
        return UsageObservation {
            measurement: MeasurementStatus::Missing,
            amounts: UsageAmounts::default(),
        };
    };
    let amounts = UsageAmounts {
        requests: Some(1),
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cached_tokens: usage.cached_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        total_tokens: usage.total_tokens,
        ..UsageAmounts::default()
    };
    match (usage.input_tokens, usage.output_tokens, usage.total_tokens) {
        (Some(input), Some(output), Some(total)) if input.checked_add(output) == Some(total) => {
            UsageObservation {
                measurement: MeasurementStatus::Reported,
                amounts: UsageAmounts {
                    cost_micros_usd: rates.map(|r| r.estimate_micros(input, output)),
                    ..amounts
                },
            }
        }
        (None, None, None) => UsageObservation {
            measurement: MeasurementStatus::Missing,
            amounts: UsageAmounts::default(),
        },
        _ => UsageObservation {
            measurement: MeasurementStatus::Partial,
            amounts,
        },
    }
}

fn status_category(status: StatusCode) -> &'static str {
    if status.is_redirection() {
        "redirect_disallowed"
    } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        "http_auth_error"
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        "http_rate_limited"
    } else if status.is_server_error() {
        "http_server_error"
    } else if status.is_client_error() {
        "http_client_error"
    } else {
        "http_non_200"
    }
}

fn log_failure(run_id: Uuid, reason: &'static str, category: &'static str) {
    tracing::warn!(
        %run_id,
        adapter_id = ADAPTER_ID,
        model = PINNED_OPENAI_MODEL_SNAPSHOT,
        reason,
        category,
        "cloud:openai attempt failed"
    );
}
