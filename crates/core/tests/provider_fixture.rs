use std::fs;
use std::path::PathBuf;

use apollo_core::comparison::{
    verify_staged_comparison, Citation, ComparisonSummary, StagedComparison,
};
use apollo_core::sources::{sha256_hex, PinnedSource, MEDIA_TYPE_MARKDOWN};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/c5_provider/openai_responses_fixture.json")
}

fn load_fixture() -> Value {
    let raw = fs::read_to_string(fixture_path()).expect("read C5.1 offline provider fixture");
    serde_json::from_str(&raw).expect("parse C5.1 offline provider fixture JSON")
}

#[derive(Debug, Deserialize)]
struct StructuredComparison {
    summary: ComparisonSummary,
    removed: Vec<StructuredDiffLine>,
    added: Vec<StructuredDiffLine>,
    citations: Vec<StructuredCitation>,
}

#[derive(Debug, Deserialize)]
struct StructuredDiffLine {
    line_number: usize,
    text: String,
}

#[derive(Debug, Deserialize)]
struct StructuredCitation {
    source_id: String,
    line_number: usize,
    excerpt: String,
}

fn validate_tool_off_request_invariants(body: &Value) -> Result<(), String> {
    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing tools array".to_string())?;
    if !tools.is_empty() {
        return Err("tools array must be empty for C5 tool-off mode".to_string());
    }
    if body.get("tool_choice").and_then(Value::as_str) != Some("none") {
        return Err("tool_choice must be \"none\"".to_string());
    }
    if body.get("parallel_tool_calls").and_then(Value::as_bool) != Some(false) {
        return Err("parallel_tool_calls must be false".to_string());
    }
    if body.get("store").and_then(Value::as_bool) != Some(false) {
        return Err("store must be false".to_string());
    }
    let format = body
        .pointer("/text/format")
        .ok_or_else(|| "missing text.format".to_string())?;
    if format.get("type").and_then(Value::as_str) != Some("json_schema") {
        return Err("text.format.type must be \"json_schema\"".to_string());
    }
    if format.get("strict").and_then(Value::as_bool) != Some(true) {
        return Err("text.format.strict must be true".to_string());
    }
    Ok(())
}

fn extract_structured_output_text(resp: &Value) -> Result<&str, String> {
    if resp.get("object").and_then(Value::as_str) != Some("response") {
        return Err("response object must be \"response\"".to_string());
    }
    if resp.get("status").and_then(Value::as_str) != Some("completed") {
        return Err("response status must be \"completed\"".to_string());
    }
    if resp.get("error") != Some(&Value::Null)
        || resp.get("incomplete_details") != Some(&Value::Null)
    {
        return Err("response error and incomplete_details must be null".to_string());
    }
    if resp.get("model").and_then(Value::as_str) != Some("gpt-5.4-mini-2026-03-17") {
        return Err("response model must match the pinned snapshot".to_string());
    }
    let output = resp
        .get("output")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing output array".to_string())?;
    if output.is_empty() {
        return Err("output array is empty".to_string());
    }
    let mut text_out: Option<&str> = None;
    for item in output {
        let item_type = item
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "output item missing type".to_string())?;
        if item_type != "message" {
            return Err(format!("disallowed non-message output item: {item_type}"));
        }
        if item.get("role").and_then(Value::as_str) != Some("assistant")
            || item.get("status").and_then(Value::as_str) != Some("completed")
        {
            return Err("output message must be completed and from the assistant".to_string());
        }
        let content = item
            .get("content")
            .and_then(Value::as_array)
            .ok_or_else(|| "message item missing content array".to_string())?;
        for part in content {
            let part_type = part
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| "content part missing type".to_string())?;
            if part_type != "output_text" {
                return Err(format!("disallowed content part type: {part_type}"));
            }
            if text_out.is_some() {
                return Err("expected exactly one output_text part".to_string());
            }
            text_out = Some(
                part.get("text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| "output_text must contain non-empty text".to_string())?,
            );
        }
    }
    text_out.ok_or_else(|| "no output_text found in response".to_string())
}

fn render_staged_comparison(
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    parsed: &StructuredComparison,
) -> Result<StagedComparison, String> {
    let mut citations = Vec::with_capacity(parsed.citations.len());
    for c in &parsed.citations {
        let ref_id = if c.source_id == left.source_id {
            left.ref_id
        } else if c.source_id == right.source_id {
            right.ref_id
        } else {
            return Err(format!("unknown cited source_id: {}", c.source_id));
        };
        citations.push(Citation {
            ref_id,
            source_id: c.source_id.clone(),
            line_number: c.line_number,
            excerpt: c.excerpt.clone(),
        });
    }

    let mut md = String::new();
    md.push_str("# Comparison Report\n\n");
    md.push_str("## Goal\n\n");
    md.push_str(goal);
    md.push_str("\n\n## Sources\n\n");
    md.push_str(&format!(
        "1. `{}` (ref: `{}`, sha256: `{}`)\n",
        left.source_id, left.ref_id, left.sha256
    ));
    md.push_str(&format!(
        "2. `{}` (ref: `{}`, sha256: `{}`)\n",
        right.source_id, right.ref_id, right.sha256
    ));
    md.push_str("\n## Summary\n\n");
    md.push_str(&format!(
        "- Shared lines: {}\n- Removed from first revision: {}\n- Added in second revision: {}\n",
        parsed.summary.shared_lines, parsed.summary.removed_lines, parsed.summary.added_lines
    ));
    md.push_str("\n## Differences\n\n");
    if parsed.removed.is_empty() && parsed.added.is_empty() {
        md.push_str("No textual differences between the two pinned revisions.\n");
    } else {
        for line in &parsed.removed {
            md.push_str(&format!("- [L{}] {}\n", line.line_number, line.text));
        }
        for line in &parsed.added {
            md.push_str(&format!("+ [L{}] {}\n", line.line_number, line.text));
        }
    }
    md.push_str("\n## Citations\n\n");
    for c in &citations {
        md.push_str(&format!(
            "- [{}:L{}] {}\n",
            c.ref_id, c.line_number, c.excerpt
        ));
    }

    let report_bytes = md.into_bytes();
    let report_sha256 = sha256_hex(&report_bytes);
    Ok(StagedComparison {
        report_bytes,
        report_sha256,
        summary: parsed.summary,
        citations,
    })
}

fn load_pinned_sources(fixture: &Value) -> (String, Vec<PinnedSource>) {
    let goal = fixture["synthetic_inputs"]["goal"]
        .as_str()
        .expect("synthetic goal")
        .to_string();
    let sources = fixture["synthetic_inputs"]["sources"]
        .as_array()
        .expect("synthetic sources");
    let pinned = sources
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let content = s["content"].as_str().expect("source content");
            let bytes = content.as_bytes().to_vec();
            let sha = s["sha256"].as_str().expect("source sha256").to_string();
            assert_eq!(sha256_hex(&bytes), sha, "fixture sha256 must match content");
            PinnedSource {
                ref_id: Uuid::parse_str(s["ref_id"].as_str().expect("ref_id")).expect("valid uuid"),
                source_id: s["source_id"].as_str().expect("source_id").to_string(),
                source_order: (idx as i64) + 1,
                sha256: sha,
                media_type: MEDIA_TYPE_MARKDOWN.to_string(),
                bytes,
                file_identity: None,
            }
        })
        .collect();
    (goal, pinned)
}

#[test]
fn c5_1_capabilities_and_request_invariants_pass_offline() {
    let fixture = load_fixture();
    let caps = &fixture["capabilities"];
    assert_eq!(caps["adapter_id"], "api:openai-responses");
    assert_eq!(caps["endpoint"], "https://api.openai.com/v1/responses");
    assert_eq!(caps["model"], "gpt-5.4-mini-2026-03-17");
    assert_eq!(caps["structured_outputs"], true);
    assert_eq!(caps["strict_json_schema"], true);
    assert_eq!(caps["host_tools"], false);
    assert_eq!(caps["provider_tools_disabled"], true);
    assert_eq!(caps["native_skills_disabled"], true);
    assert_eq!(caps["store_response"], false);
    assert!(
        !caps["live_verification_required"]
            .as_array()
            .expect("live verification list")
            .is_empty(),
        "must record capabilities requiring live C5.3 verification"
    );
    assert_eq!(
        caps["destination_approval_required_before_c5_3"]["endpoint"],
        "https://api.openai.com/v1/responses"
    );

    let req = &fixture["valid_request"];
    assert_eq!(req["method"], "POST");
    assert_eq!(req["endpoint"], "https://api.openai.com/v1/responses");
    assert_eq!(
        req["headers"]["Authorization"],
        "Bearer <REDACTED_OPENAI_API_KEY>"
    );
    assert_eq!(req["body"]["model"], "gpt-5.4-mini-2026-03-17");
    assert_eq!(req["body"]["service_tier"], "default");
    validate_tool_off_request_invariants(&req["body"])
        .expect("valid_request must satisfy tool-off and strict schema invariants");
    let (goal, pinned) = load_pinned_sources(&fixture);
    let [left, right] = pinned.as_slice() else {
        panic!("fixture must contain exactly two sources");
    };
    let expected_input = format!(
        "Goal: {goal}\n\nSource 1 ({}, sha256={}):\n{}\nSource 2 ({}, sha256={}):\n{}",
        left.source_id,
        left.sha256,
        std::str::from_utf8(&left.bytes).expect("left Markdown source"),
        right.source_id,
        right.sha256,
        std::str::from_utf8(&right.bytes).expect("right Markdown source"),
    );
    assert_eq!(
        req["body"]["input"],
        serde_json::json!([{ "role": "user", "content": expected_input }])
    );

    // Verify rejected request fixtures fail closed.
    for case in [
        "non_empty_tools",
        "tool_choice_auto",
        "store_enabled",
        "non_strict_schema",
    ] {
        let bad_req = &fixture["rejected_requests"][case];
        assert!(
            validate_tool_off_request_invariants(bad_req).is_err(),
            "unsafe request case '{case}' must be rejected"
        );
    }
}

#[test]
fn c5_1_valid_structured_output_passes_schema_and_independent_verifier() {
    let fixture = load_fixture();
    let (goal, pinned) = load_pinned_sources(&fixture);
    assert_eq!(pinned.len(), 2);

    let schema = fixture
        .pointer("/valid_request/body/text/format/schema")
        .expect("embedded json schema");
    let validator = jsonschema::validator_for(schema).expect("compile json schema");

    let text = extract_structured_output_text(&fixture["valid_response"])
        .expect("extract valid output_text");
    let parsed_val: Value = serde_json::from_str(text).expect("parse structured output JSON");
    assert!(
        validator.is_valid(&parsed_val),
        "valid_response JSON must satisfy embedded strict JSON Schema"
    );

    let structured: StructuredComparison =
        serde_json::from_str(text).expect("deserialize StructuredComparison");
    let staged = render_staged_comparison(&goal, &pinned[0], &pinned[1], &structured)
        .expect("render StagedComparison");

    let verification = verify_staged_comparison(&goal, &pinned, &staged);
    assert!(
        verification.passed,
        "valid structured provider output must pass independent Core verifier: {:?}",
        verification.checks
    );
    assert_eq!(verification.checks.len(), 5);
}

#[test]
fn c5_1_rejects_invalid_response_envelopes() {
    let fixture = load_fixture();
    for (pointer, value) in [
        ("/status", Value::from("incomplete")),
        ("/model", Value::from("gpt-5.4-mini")),
        (
            "/incomplete_details",
            serde_json::json!({"reason": "max_output_tokens"}),
        ),
        ("/output/0/role", Value::from("user")),
        ("/output/0/status", Value::from("incomplete")),
        ("/output/0/content/0/text", Value::from("")),
    ] {
        let mut response = fixture["valid_response"].clone();
        *response.pointer_mut(pointer).expect("fixture field") = value;
        assert!(
            extract_structured_output_text(&response).is_err(),
            "accepted invalid field {pointer}"
        );
    }
}

#[test]
fn c5_1_fail_closed_on_tool_call_refusal_and_hallucinated_claims() {
    let fixture = load_fixture();
    let (goal, pinned) = load_pinned_sources(&fixture);

    // 1. Unexpected tool call output item fails closed before rendering.
    let tool_err =
        extract_structured_output_text(&fixture["rejected_responses"]["tool_call_output"])
            .expect_err("tool_call output must fail closed");
    assert!(tool_err.contains("function_call"), "got: {tool_err}");

    // 2. Refusal content item fails closed before rendering.
    let refusal_err =
        extract_structured_output_text(&fixture["rejected_responses"]["refusal_output"])
            .expect_err("refusal output must fail closed");
    assert!(refusal_err.contains("refusal"), "got: {refusal_err}");

    // 3. Schema-valid but hallucinated claims are rejected by independent Core verifier.
    let schema = fixture
        .pointer("/valid_request/body/text/format/schema")
        .expect("embedded json schema");
    let validator = jsonschema::validator_for(schema).expect("compile json schema");

    let text = extract_structured_output_text(
        &fixture["rejected_responses"]["hallucinated_claims_output"],
    )
    .expect("extract hallucinated output_text");
    let parsed_val: Value = serde_json::from_str(text).expect("parse hallucinated JSON");
    assert!(
        validator.is_valid(&parsed_val),
        "hallucinated fixture is intentionally schema-valid to test independent Core checks"
    );
    let structured: StructuredComparison =
        serde_json::from_str(text).expect("deserialize hallucinated StructuredComparison");
    let staged = render_staged_comparison(&goal, &pinned[0], &pinned[1], &structured)
        .expect("render hallucinated StagedComparison");

    let verification = verify_staged_comparison(&goal, &pinned, &staged);
    assert!(
        !verification.passed,
        "independent Core verifier must reject hallucinated comparison claims"
    );
    let claims_check = verification
        .checks
        .iter()
        .find(|c| c.code == "comparison_claims_valid")
        .expect("comparison_claims_valid check present");
    assert_eq!(claims_check.status, "failed");
}
