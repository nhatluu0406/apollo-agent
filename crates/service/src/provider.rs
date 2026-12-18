use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use apollo_core::comparison::{
    parse_json_strict_no_duplicate_keys, render_comparison_report, Citation, ComparisonDiffLine,
    ComparisonDraft, ComparisonSummary, StagedComparison,
};
use apollo_core::sources::{validate_markdown_bytes, PinnedSource};
use axum::body::{to_bytes, Body};
use hyper::client::conn::http1;
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use uuid::Uuid;

pub mod https;

pub const ADAPTER_ID: &str = "api:openai-responses";
pub const PINNED_OPENAI_RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";
pub const PINNED_OPENAI_MODEL_SNAPSHOT: &str = "gpt-5.4-mini-2026-03-17";
pub const DEFAULT_PROVIDER_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 256 * 1024;

const RESPONSES_PATH: &str = "/v1/responses";
const MAX_OUTPUT_TOKENS: u32 = 4096;
const SYSTEM_INSTRUCTIONS: &str = "Compare the two pinned Markdown revisions strictly and emit JSON conforming to apollo_comparison_v1. Do not invoke any tools.";

/// Typed provider failure categories. Never holds bearer tokens, provider HTTP
/// error bodies, or raw source/request content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    Configuration(&'static str),
    Unavailable(&'static str),
    Timeout,
    InvalidOutput(&'static str),
    Cancelled,
}

impl ProviderError {
    pub fn outcome_reason(&self) -> &'static str {
        match self {
            Self::Configuration(_) | Self::Unavailable(_) => "provider_unavailable",
            Self::Timeout => "provider_timeout",
            Self::InvalidOutput(_) => "provider_invalid_output",
            Self::Cancelled => "stop_requested",
        }
    }

    pub fn diagnostic_category(&self) -> &'static str {
        match self {
            Self::Configuration(c) => c,
            Self::Unavailable(c) => c,
            Self::Timeout => "timeout",
            Self::InvalidOutput(c) => c,
            Self::Cancelled => "stop_requested",
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}",
            self.outcome_reason(),
            self.diagnostic_category()
        )
    }
}

impl std::error::Error for ProviderError {}

/// Single service-owned OpenAI Responses adapter for C5.2 local replay qualification.
/// Live remote dispatch is intentionally not enabled in C5.2.
#[derive(Clone)]
pub struct OpenAiResponsesAdapter {
    logical_endpoint: String,
    model: String,
    api_key: String,
    replay_addr: SocketAddr,
    timeout: Duration,
    max_response_bytes: usize,
}

impl fmt::Debug for OpenAiResponsesAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiResponsesAdapter")
            .field("adapter_id", &ADAPTER_ID)
            .field("logical_endpoint", &self.logical_endpoint)
            .field("model", &self.model)
            .field("api_key", &"[REDACTED]")
            .field("replay_addr", &self.replay_addr)
            .field("timeout", &self.timeout)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

impl OpenAiResponsesAdapter {
    /// Constructs an adapter pinned to the accepted C5.1 endpoint and model snapshot,
    /// bound strictly to a loopback local replay transport (no live remote dispatch).
    pub fn new_local_replay(
        replay_addr: SocketAddr,
        api_key: impl Into<String>,
        logical_endpoint: impl Into<String>,
        model: impl Into<String>,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> Result<Self, ProviderError> {
        if !replay_addr.ip().is_loopback() {
            return Err(ProviderError::Configuration("non_loopback_replay_rejected"));
        }
        let logical_endpoint = logical_endpoint.into();
        if logical_endpoint != PINNED_OPENAI_RESPONSES_ENDPOINT {
            return Err(ProviderError::Configuration("unpinned_endpoint"));
        }
        let model = model.into();
        if model != PINNED_OPENAI_MODEL_SNAPSHOT {
            return Err(ProviderError::Configuration("unpinned_model_snapshot"));
        }
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(ProviderError::Configuration("missing_api_key"));
        }
        if timeout.is_zero() || max_response_bytes == 0 {
            return Err(ProviderError::Configuration("invalid_bounds"));
        }
        Ok(Self {
            logical_endpoint,
            model,
            api_key,
            replay_addr,
            timeout,
            max_response_bytes,
        })
    }

    /// Executes one bounded, non-retrying, tool-off structured-output comparison request
    /// against the local replay transport, aborting immediately if `cancel_fut` resolves.
    pub async fn compare_pinned_sources<F>(
        &self,
        run_id: Uuid,
        goal: &str,
        left: &PinnedSource,
        right: &PinnedSource,
        cancel_fut: F,
    ) -> Result<StagedComparison, ProviderError>
    where
        F: Future<Output = ()>,
    {
        let request_body = build_request_body(&self.model, goal, left, right)?;
        let raw_response = tokio::select! {
            biased;
            _ = cancel_fut => {
                tracing::info!(
                    %run_id,
                    adapter_id = ADAPTER_ID,
                    model = %self.model,
                    reason = "stop_requested",
                    "aborted in-flight provider request due to cancellation"
                );
                return Err(ProviderError::Cancelled);
            }
            res = tokio::time::timeout(self.timeout, self.send_single_request(request_body)) => {
                match res {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(err)) => {
                        tracing::warn!(
                            %run_id,
                            adapter_id = ADAPTER_ID,
                            model = %self.model,
                            reason = err.outcome_reason(),
                            category = err.diagnostic_category(),
                            "provider transport or status failure"
                        );
                        crate::diagnostics::note_provider_failure(err.outcome_reason());
                        return Err(err);
                    }
                    Err(_) => {
                        tracing::warn!(
                            %run_id,
                            adapter_id = ADAPTER_ID,
                            model = %self.model,
                            reason = "provider_timeout",
                            category = "timeout",
                            "provider request timed out"
                        );
                        crate::diagnostics::note_provider_failure("provider_timeout");
                        return Err(ProviderError::Timeout);
                    }
                }
            }
        };

        match parse_and_render_response(&self.model, goal, left, right, &raw_response) {
            Ok(staged) => Ok(staged),
            Err(err) => {
                tracing::warn!(
                    %run_id,
                    adapter_id = ADAPTER_ID,
                    model = %self.model,
                    reason = err.outcome_reason(),
                    category = err.diagnostic_category(),
                    "provider output failed strict fail-closed validation"
                );
                Err(err)
            }
        }
    }

    async fn send_single_request(&self, body_bytes: Vec<u8>) -> Result<Vec<u8>, ProviderError> {
        // Direct TCP connection to loopback replay transport:
        // - Zero proxy resolution (no HTTP_PROXY / HTTPS_PROXY)
        // - Zero redirect following (single HTTP/1.1 exchange)
        // - Zero automatic retries
        let stream = TcpStream::connect(self.replay_addr)
            .await
            .map_err(|_| ProviderError::Unavailable("connect_failed"))?;
        let io = TokioIo::new(stream);
        let (mut sender, conn) = http1::handshake(io)
            .await
            .map_err(|_| ProviderError::Unavailable("handshake_failed"))?;

        // Keep the driver owned by the request so dropping this future on Stop
        // or timeout also aborts the connection task.
        let mut connection = JoinSet::new();
        connection.spawn(async move {
            let _ = conn.await;
        });

        let req = Request::builder()
            .method(Method::POST)
            .uri(RESPONSES_PATH)
            .header("host", self.replay_addr.to_string())
            .header("authorization", format!("Bearer {}", self.api_key))
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .header("connection", "close")
            .body(Body::from(body_bytes))
            .map_err(|_| ProviderError::Configuration("request_build_failed"))?;

        let resp = sender
            .send_request(req)
            .await
            .map_err(|_| ProviderError::Unavailable("send_failed"))?;

        let status = resp.status();
        if status != StatusCode::OK {
            let category = if status.is_redirection() {
                "redirect_disallowed"
            } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                "http_auth_error"
            } else if status == StatusCode::TOO_MANY_REQUESTS {
                "http_rate_limited"
            } else if status.is_server_error() {
                "http_server_error"
            } else {
                "http_non_200"
            };
            return Err(ProviderError::Unavailable(category));
        }

        let collected = to_bytes(Body::new(resp.into_body()), self.max_response_bytes)
            .await
            .map_err(|_| ProviderError::InvalidOutput("response_body_read_or_limit_exceeded"))?;
        Ok(collected.to_vec())
    }
}

#[derive(Serialize)]
struct ResponsesRequest<'a> {
    model: &'a str,
    instructions: &'static str,
    input: [ResponsesInputMessage; 1],
    text: ResponsesTextConfig,
    tools: [Value; 0],
    tool_choice: &'static str,
    parallel_tool_calls: bool,
    store: bool,
    service_tier: &'static str,
    max_output_tokens: u32,
    reasoning: ResponsesReasoningConfig,
}

#[derive(Serialize)]
struct ResponsesInputMessage {
    role: &'static str,
    content: String,
}

#[derive(Serialize)]
struct ResponsesTextConfig {
    format: ResponsesTextFormat,
}

#[derive(Serialize)]
struct ResponsesTextFormat {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'static str,
    strict: bool,
    schema: Value,
}

#[derive(Serialize)]
struct ResponsesReasoningConfig {
    effort: &'static str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuredComparisonPayload {
    summary: StructuredSummaryPayload,
    removed: Vec<StructuredDiffLinePayload>,
    added: Vec<StructuredDiffLinePayload>,
    citations: Vec<StructuredCitationPayload>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuredSummaryPayload {
    shared_lines: usize,
    removed_lines: usize,
    added_lines: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuredDiffLinePayload {
    line_number: usize,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuredCitationPayload {
    source_id: String,
    line_number: usize,
    excerpt: String,
}

/// Strict `apollo_comparison_v1` JSON Schema shared by structured-output adapters.
pub(crate) fn comparison_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": {
                "type": "object",
                "properties": {
                    "shared_lines": { "type": "integer", "minimum": 0 },
                    "removed_lines": { "type": "integer", "minimum": 0 },
                    "added_lines": { "type": "integer", "minimum": 0 }
                },
                "required": ["shared_lines", "removed_lines", "added_lines"],
                "additionalProperties": false
            },
            "removed": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "line_number": { "type": "integer", "minimum": 1 },
                        "text": { "type": "string" }
                    },
                    "required": ["line_number", "text"],
                    "additionalProperties": false
                }
            },
            "added": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "line_number": { "type": "integer", "minimum": 1 },
                        "text": { "type": "string" }
                    },
                    "required": ["line_number", "text"],
                    "additionalProperties": false
                }
            },
            "citations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "source_id": { "type": "string" },
                        "line_number": { "type": "integer", "minimum": 1 },
                        "excerpt": { "type": "string" }
                    },
                    "required": ["source_id", "line_number", "excerpt"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["summary", "removed", "added", "citations"],
        "additionalProperties": false
    })
}

pub(crate) fn build_request_body(
    model: &str,
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
) -> Result<Vec<u8>, ProviderError> {
    build_request_body_bounded(model, goal, left, right, MAX_OUTPUT_TOKENS)
}

/// Upper bound for `max_output_tokens` on every request.
pub(crate) const MAX_REQUEST_OUTPUT_TOKENS: u32 = MAX_OUTPUT_TOKENS;

pub(crate) fn build_request_body_bounded(
    model: &str,
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    max_output_tokens: u32,
) -> Result<Vec<u8>, ProviderError> {
    let left_text = validate_markdown_bytes(&left.bytes)
        .map_err(|_| ProviderError::InvalidOutput("invalid_left_pinned_source"))?;
    let right_text = validate_markdown_bytes(&right.bytes)
        .map_err(|_| ProviderError::InvalidOutput("invalid_right_pinned_source"))?;

    // Include ONLY task goal and the two authorized pinned revisions (source_id, sha256, markdown).
    // Revision UUIDs (ref_id), local Windows paths, and ungranted data are never included.
    let prompt = format!(
        "Goal: {goal}\n\nSource 1 ({}, sha256={}):\n{left_text}\nSource 2 ({}, sha256={}):\n{right_text}",
        left.source_id, left.sha256, right.source_id, right.sha256
    );

    let payload = ResponsesRequest {
        model,
        instructions: SYSTEM_INSTRUCTIONS,
        input: [ResponsesInputMessage {
            role: "user",
            content: prompt,
        }],
        text: ResponsesTextConfig {
            format: ResponsesTextFormat {
                kind: "json_schema",
                name: "apollo_comparison_v1",
                strict: true,
                schema: comparison_output_schema(),
            },
        },
        tools: [],
        tool_choice: "none",
        parallel_tool_calls: false,
        store: false,
        service_tier: "default",
        max_output_tokens: max_output_tokens.min(MAX_OUTPUT_TOKENS),
        reasoning: ResponsesReasoningConfig { effort: "none" },
    };

    serde_json::to_vec(&payload).map_err(|_| ProviderError::Configuration("request_encode_failed"))
}

fn parse_and_render_response(
    expected_model: &str,
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    raw_bytes: &[u8],
) -> Result<StagedComparison, ProviderError> {
    let envelope = parse_json_strict_no_duplicate_keys(raw_bytes)
        .map_err(|_| ProviderError::InvalidOutput("malformed_or_duplicate_envelope_json"))?;

    let text = extract_validated_output_text(&envelope, expected_model)?;
    render_structured_comparison(goal, left, right, text.as_bytes())
        .map_err(ProviderError::InvalidOutput)
}

/// Non-secret evidence read from a Responses envelope before its output is validated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResponseEvidence {
    pub id: Option<String>,
    pub model: Option<String>,
    pub usage: Option<ResponseUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResponseUsage {
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
}

const MAX_RESPONSE_ID_LEN: usize = 128;

/// Strictly parses a 200 Responses body. Evidence (response ID, returned model, usage) is
/// returned whenever the envelope itself parses, even if the output is then rejected.
pub(crate) fn parse_response_with_evidence(
    expected_model: &str,
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    raw_bytes: &[u8],
) -> (
    Option<ResponseEvidence>,
    Result<StagedComparison, ProviderError>,
) {
    let Ok(envelope) = parse_json_strict_no_duplicate_keys(raw_bytes) else {
        return (
            None,
            Err(ProviderError::InvalidOutput(
                "malformed_or_duplicate_envelope_json",
            )),
        );
    };
    let token = |v: Option<&Value>| v.and_then(Value::as_i64).filter(|n| *n >= 0);
    let usage = envelope
        .get("usage")
        .filter(|u| u.is_object())
        .map(|u| ResponseUsage {
            input_tokens: token(u.get("input_tokens")),
            output_tokens: token(u.get("output_tokens")),
            total_tokens: token(u.get("total_tokens")),
            cached_tokens: token(u.pointer("/input_tokens_details/cached_tokens")),
            reasoning_tokens: token(u.pointer("/output_tokens_details/reasoning_tokens")),
        });
    let opaque = |key: &str| {
        envelope
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= MAX_RESPONSE_ID_LEN
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
            .map(str::to_string)
    };
    let evidence = ResponseEvidence {
        id: opaque("id"),
        model: opaque("model"),
        usage,
    };
    let staged = extract_validated_output_text(&envelope, expected_model).and_then(|text| {
        render_structured_comparison(goal, left, right, text.as_bytes())
            .map_err(ProviderError::InvalidOutput)
    });
    (Some(evidence), staged)
}

/// Strictly parses an `apollo_comparison_v1` payload and renders the canonical report from the
/// authoritative goal and pinned sources. Errors are redacted diagnostic codes.
pub(crate) fn render_structured_comparison(
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    structured_json: &[u8],
) -> Result<StagedComparison, &'static str> {
    let inner_value = parse_json_strict_no_duplicate_keys(structured_json)
        .map_err(|_| "malformed_or_duplicate_structured_json")?;
    let parsed: StructuredComparisonPayload =
        serde_json::from_value(inner_value).map_err(|_| "schema_or_unknown_field_violation")?;

    for line in parsed.removed.iter().chain(parsed.added.iter()) {
        if line.line_number == 0 {
            return Err("invalid_line_number_zero");
        }
    }

    let mut citations = Vec::with_capacity(parsed.citations.len());
    for c in parsed.citations {
        if c.line_number == 0 {
            return Err("invalid_citation_line_zero");
        }
        let ref_id = if c.source_id == left.source_id {
            left.ref_id
        } else if c.source_id == right.source_id {
            right.ref_id
        } else {
            return Err("unknown_cited_source_id");
        };
        citations.push(Citation {
            ref_id,
            source_id: c.source_id,
            line_number: c.line_number,
            excerpt: c.excerpt,
        });
    }

    let draft = ComparisonDraft {
        summary: ComparisonSummary {
            shared_lines: parsed.summary.shared_lines,
            removed_lines: parsed.summary.removed_lines,
            added_lines: parsed.summary.added_lines,
        },
        removed: parsed
            .removed
            .into_iter()
            .map(|l| ComparisonDiffLine {
                line_number: l.line_number,
                text: l.text,
            })
            .collect(),
        added: parsed
            .added
            .into_iter()
            .map(|l| ComparisonDiffLine {
                line_number: l.line_number,
                text: l.text,
            })
            .collect(),
        citations,
    };

    Ok(render_comparison_report(goal, left, right, draft))
}

fn extract_validated_output_text<'a>(
    envelope: &'a Value,
    expected_model: &str,
) -> Result<&'a str, ProviderError> {
    if envelope.get("object").and_then(Value::as_str) != Some("response") {
        return Err(ProviderError::InvalidOutput("invalid_envelope_object"));
    }
    if envelope.get("status").and_then(Value::as_str) != Some("completed") {
        return Err(ProviderError::InvalidOutput("response_not_completed"));
    }
    if envelope.get("model").and_then(Value::as_str) != Some(expected_model) {
        return Err(ProviderError::InvalidOutput("wrong_model_snapshot"));
    }
    if envelope.get("error") != Some(&Value::Null) {
        return Err(ProviderError::InvalidOutput("non_null_response_error"));
    }
    if envelope.get("incomplete_details") != Some(&Value::Null) {
        return Err(ProviderError::InvalidOutput("truncated_incomplete_details"));
    }

    let output = envelope
        .get("output")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or(ProviderError::InvalidOutput("missing_or_empty_output"))?;

    let mut text_out: Option<&str> = None;
    for item in output {
        let item_type = item
            .get("type")
            .and_then(Value::as_str)
            .ok_or(ProviderError::InvalidOutput("missing_output_item_type"))?;
        if item_type != "message" {
            return Err(ProviderError::InvalidOutput("unexpected_output_item_type"));
        }
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            return Err(ProviderError::InvalidOutput("invalid_message_role"));
        }
        if item.get("status").and_then(Value::as_str) != Some("completed") {
            return Err(ProviderError::InvalidOutput("message_not_completed"));
        }
        let content = item
            .get("content")
            .and_then(Value::as_array)
            .filter(|arr| !arr.is_empty())
            .ok_or(ProviderError::InvalidOutput("missing_or_empty_content"))?;
        for part in content {
            let part_type = part
                .get("type")
                .and_then(Value::as_str)
                .ok_or(ProviderError::InvalidOutput("missing_content_part_type"))?;
            if part_type == "refusal" {
                return Err(ProviderError::InvalidOutput("model_refusal"));
            }
            if part_type != "output_text" {
                return Err(ProviderError::InvalidOutput("unexpected_content_part_type"));
            }
            if text_out.is_some() {
                return Err(ProviderError::InvalidOutput("multiple_output_text_parts"));
            }
            let text = part
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .ok_or(ProviderError::InvalidOutput("empty_output_text"))?;
            text_out = Some(text);
        }
    }

    text_out.ok_or(ProviderError::InvalidOutput("missing_output_text"))
}
