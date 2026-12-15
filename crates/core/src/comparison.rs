use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::admission::MAX_SOURCE_ID_LEN;
use crate::runs::RunError;
use crate::sources::{sha256_hex, validate_markdown_bytes, PinnedSource};
use crate::wire::{Check, EvidenceRef};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidatedDecisionResponse {
    Select(String),
    Deny,
}

impl ValidatedDecisionResponse {
    pub fn action_str(&self) -> &'static str {
        match self {
            Self::Select(_) => "select",
            Self::Deny => "deny",
        }
    }

    pub fn option_id(&self) -> Option<&str> {
        match self {
            Self::Select(opt) => Some(opt.as_str()),
            Self::Deny => None,
        }
    }
}

/// Strictly parses a `DecisionResponse` JSON payload, rejecting duplicate keys,
/// unknown fields, and invalid action/option combinations.
pub fn parse_decision_response_json_strict(
    bytes: &[u8],
) -> Result<ValidatedDecisionResponse, RunError> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = NoDuplicateKeysValue
        .deserialize(&mut de)
        .map_err(|e| RunError::InvalidRequest(format!("invalid JSON: {e}")))?;
    de.end()
        .map_err(|e| RunError::InvalidRequest(format!("trailing JSON data: {e}")))?;

    let obj = value.as_object().ok_or_else(|| {
        RunError::InvalidRequest("decision response must be a JSON object".into())
    })?;

    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| RunError::InvalidRequest("missing or non-string 'action'".into()))?;

    match action {
        "select" => {
            for key in obj.keys() {
                if key != "action" && key != "option_id" {
                    return Err(RunError::InvalidRequest(format!(
                        "unknown decision response field: {key}"
                    )));
                }
            }
            let option_id = obj
                .get("option_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RunError::InvalidRequest("select decision requires string 'option_id'".into())
                })?;
            if option_id.is_empty() || option_id.len() > MAX_SOURCE_ID_LEN {
                return Err(RunError::InvalidRequest(
                    "option_id must be 1..=128 bytes".into(),
                ));
            }
            Ok(ValidatedDecisionResponse::Select(option_id.to_string()))
        }
        "deny" => {
            for key in obj.keys() {
                if key != "action" {
                    return Err(RunError::InvalidRequest(format!(
                        "deny decision must not include field: {key}"
                    )));
                }
            }
            Ok(ValidatedDecisionResponse::Deny)
        }
        other => Err(RunError::InvalidRequest(format!(
            "unsupported decision action: {other}"
        ))),
    }
}

struct NoDuplicateKeysValue;

impl<'de> DeserializeSeed<'de> for NoDuplicateKeysValue {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ValueVisitor;

        impl<'de> Visitor<'de> for ValueVisitor {
            type Value = Value;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any valid JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(Value::Bool(v))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(Value::Number(v.into()))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(Value::Number(v.into()))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                serde_json::Number::from_f64(v)
                    .map(Value::Number)
                    .ok_or_else(|| de::Error::custom("non-finite float"))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Value::String(v.to_string()))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(Value::String(v))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(Value::Null)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(Value::Null)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let mut vec = Vec::new();
                while let Some(elem) = seq.next_element_seed(NoDuplicateKeysValue)? {
                    vec.push(elem);
                }
                Ok(Value::Array(vec))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut obj = Map::new();
                let mut seen = HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("duplicate JSON key: {key}")));
                    }
                    let val = map.next_value_seed(NoDuplicateKeysValue)?;
                    obj.insert(key, val);
                }
                Ok(Value::Object(obj))
            }
        }

        deserializer.deserialize_any(ValueVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    pub ref_id: Uuid,
    pub source_id: String,
    pub line_number: usize,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedComparison {
    pub report_bytes: Vec<u8>,
    pub report_sha256: String,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerificationResult {
    pub passed: bool,
    pub checks: Vec<Check>,
    pub evidence: Vec<EvidenceRef>,
}

/// Deterministic Core comparison adapter. Stages a Markdown comparison report and exact
/// source citations without performing any filesystem or network side effects.
pub fn compare_pinned_sources(
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
) -> Result<StagedComparison, RunError> {
    let left_text = validate_markdown_bytes(&left.bytes)
        .map_err(|e| RunError::Internal(format!("left pinned source invalid: {e}")))?;
    let right_text = validate_markdown_bytes(&right.bytes)
        .map_err(|e| RunError::Internal(format!("right pinned source invalid: {e}")))?;

    let left_lines: Vec<&str> = left_text.lines().collect();
    let right_lines: Vec<&str> = right_text.lines().collect();

    let left_set: HashSet<&str> = left_lines.iter().copied().collect();
    let right_set: HashSet<&str> = right_lines.iter().copied().collect();

    let removed: Vec<(usize, &str)> = left_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !right_set.contains(*line))
        .map(|(i, line)| (i + 1, *line))
        .collect();
    let added: Vec<(usize, &str)> = right_lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !left_set.contains(*line))
        .map(|(i, line)| (i + 1, *line))
        .collect();
    let shared_count = left_lines
        .iter()
        .filter(|line| right_set.contains(*line))
        .count();

    let mut citations = Vec::new();
    // Pick first non-empty line (or line 1) from each pinned revision as deterministic anchor citations.
    let (left_line_no, left_excerpt) = first_citation_line(&left_lines);
    citations.push(Citation {
        ref_id: left.ref_id,
        source_id: left.source_id.clone(),
        line_number: left_line_no,
        excerpt: left_excerpt.to_string(),
    });
    let (right_line_no, right_excerpt) = first_citation_line(&right_lines);
    citations.push(Citation {
        ref_id: right.ref_id,
        source_id: right.source_id.clone(),
        line_number: right_line_no,
        excerpt: right_excerpt.to_string(),
    });

    // Add up to 3 diff-line citations per side for changed lines not already cited.
    for (line_no, line) in removed.iter().take(3) {
        if *line_no != left_line_no && !line.trim().is_empty() {
            citations.push(Citation {
                ref_id: left.ref_id,
                source_id: left.source_id.clone(),
                line_number: *line_no,
                excerpt: (*line).to_string(),
            });
        }
    }
    for (line_no, line) in added.iter().take(3) {
        if *line_no != right_line_no && !line.trim().is_empty() {
            citations.push(Citation {
                ref_id: right.ref_id,
                source_id: right.source_id.clone(),
                line_number: *line_no,
                excerpt: (*line).to_string(),
            });
        }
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
        "- Shared lines: {shared_count}\n- Removed from first revision: {}\n- Added in second revision: {}\n",
        removed.len(),
        added.len()
    ));
    md.push_str("\n## Differences\n\n");
    if removed.is_empty() && added.is_empty() {
        md.push_str("No textual differences between the two pinned revisions.\n");
    } else {
        for (line_no, line) in &removed {
            md.push_str(&format!("- [L{line_no}] {line}\n"));
        }
        for (line_no, line) in &added {
            md.push_str(&format!("+ [L{line_no}] {line}\n"));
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
        citations,
    })
}

fn first_citation_line<'a>(lines: &[&'a str]) -> (usize, &'a str) {
    for (idx, line) in lines.iter().enumerate() {
        if !line.trim().is_empty() {
            return (idx + 1, *line);
        }
    }
    (1, lines.first().copied().unwrap_or(""))
}

/// Independent Core verifier. Resolves citations against the original pinned source bytes,
/// validates pinned revision digests, checks required report structure, and validates the
/// exact staged report digest.
pub fn verify_staged_comparison(
    goal: &str,
    pinned: &[PinnedSource],
    staged: &StagedComparison,
) -> VerificationResult {
    let evidence: Vec<EvidenceRef> = pinned
        .iter()
        .map(|p| EvidenceRef {
            ref_id: p.ref_id,
            sha256: Some(p.sha256.clone()),
            kind: Some("source_snapshot".into()),
        })
        .collect();

    let by_ref: BTreeMap<Uuid, &PinnedSource> = pinned.iter().map(|p| (p.ref_id, p)).collect();

    // Check 1: Pinned revisions valid (2 distinct refs, valid UTF-8, exact SHA-256).
    let revisions_ok = pinned.len() == 2
        && pinned[0].ref_id != pinned[1].ref_id
        && pinned
            .iter()
            .all(|p| validate_markdown_bytes(&p.bytes).is_ok() && sha256_hex(&p.bytes) == p.sha256);

    // Check 2: Staged digest matches exact bytes.
    let digest_ok =
        sha256_hex(&staged.report_bytes) == staged.report_sha256 && !staged.report_bytes.is_empty();

    // Check 3: Required report structure.
    let report_text = std::str::from_utf8(&staged.report_bytes).ok();
    let structure_ok = match report_text {
        Some(text) if pinned.len() == 2 => {
            text.contains("# Comparison Report")
                && text.contains("## Goal")
                && text.contains(goal)
                && text.contains("## Sources")
                && text.contains("## Summary")
                && text.contains("## Citations")
                && text.contains(&pinned[0].ref_id.to_string())
                && text.contains(&pinned[0].sha256)
                && text.contains(&pinned[1].ref_id.to_string())
                && text.contains(&pinned[1].sha256)
        }
        _ => false,
    };

    // Check 4: Independent citation resolution against original pinned bytes.
    let mut cited_refs = HashSet::new();
    let citations_ok = match report_text {
        Some(text) if !staged.citations.is_empty() => {
            staged.citations.iter().all(|c| {
                let Some(src) = by_ref.get(&c.ref_id) else {
                    return false;
                };
                let Ok(src_text) = std::str::from_utf8(&src.bytes) else {
                    return false;
                };
                if c.line_number == 0 {
                    return false;
                }
                let Some(actual_line) = src_text.lines().nth(c.line_number - 1) else {
                    return false;
                };
                if actual_line != c.excerpt {
                    return false;
                }
                let expected_marker = format!("[{}:L{}] {}", c.ref_id, c.line_number, c.excerpt);
                if !text.contains(&expected_marker) {
                    return false;
                }
                cited_refs.insert(c.ref_id);
                true
            }) && pinned.iter().all(|p| cited_refs.contains(&p.ref_id))
        }
        _ => false,
    };

    let checks = vec![
        Check {
            code: "pinned_revisions_valid".into(),
            status: if revisions_ok { "passed" } else { "failed" }.into(),
            evidence: evidence.clone(),
            extra: Default::default(),
        },
        Check {
            code: "citation_resolves".into(),
            status: if citations_ok { "passed" } else { "failed" }.into(),
            evidence: evidence.clone(),
            extra: Default::default(),
        },
        Check {
            code: "report_structure_valid".into(),
            status: if structure_ok { "passed" } else { "failed" }.into(),
            evidence: evidence.clone(),
            extra: Default::default(),
        },
        Check {
            code: "staged_digest_matches".into(),
            status: if digest_ok { "passed" } else { "failed" }.into(),
            evidence: evidence.clone(),
            extra: Default::default(),
        },
    ];

    let passed = revisions_ok && citations_ok && structure_ok && digest_ok;
    VerificationResult {
        passed,
        checks,
        evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::MEDIA_TYPE_MARKDOWN;

    fn sample_pin(source_id: &str, order: i64, content: &[u8]) -> PinnedSource {
        PinnedSource {
            ref_id: Uuid::new_v4(),
            source_id: source_id.into(),
            source_order: order,
            sha256: sha256_hex(content),
            media_type: MEDIA_TYPE_MARKDOWN.into(),
            bytes: content.to_vec(),
            file_identity: None,
        }
    }

    #[test]
    fn decision_response_strict_parser_enforces_contract() {
        let sel =
            parse_decision_response_json_strict(br#"{"action":"select","option_id":"policy-new"}"#)
                .unwrap();
        assert_eq!(sel, ValidatedDecisionResponse::Select("policy-new".into()));

        let deny = parse_decision_response_json_strict(br#"{"action":"deny"}"#).unwrap();
        assert_eq!(deny, ValidatedDecisionResponse::Deny);

        // Reject deny with option_id, duplicate keys, unknown fields.
        assert!(parse_decision_response_json_strict(
            br#"{"action":"deny","option_id":"policy-new"}"#
        )
        .is_err());
        assert!(parse_decision_response_json_strict(
            br#"{"action":"select","action":"select","option_id":"a"}"#
        )
        .is_err());
        assert!(parse_decision_response_json_strict(
            br#"{"action":"select","option_id":"a","extra":1}"#
        )
        .is_err());
    }

    #[test]
    fn compare_and_verify_passes_valid_and_rejects_tampered_citation_or_digest() {
        let left = sample_pin("old", 0, b"# Policy\nRule A: 30 days\nRule B: TLS\n");
        let right = sample_pin("new", 1, b"# Policy\nRule A: 60 days\nRule B: TLS\n");
        let staged = compare_pinned_sources("Compare policy revisions", &left, &right).unwrap();
        let res = verify_staged_comparison(
            "Compare policy revisions",
            &[left.clone(), right.clone()],
            &staged,
        );
        assert!(res.passed, "expected checks to pass: {:?}", res.checks);

        // Tamper citation excerpt -> citation_resolves must fail.
        let mut bad_cite = staged.clone();
        bad_cite.citations[0].excerpt = "Fabricated line".into();
        let res_cite = verify_staged_comparison(
            "Compare policy revisions",
            &[left.clone(), right.clone()],
            &bad_cite,
        );
        assert!(!res_cite.passed);
        assert_eq!(
            res_cite
                .checks
                .iter()
                .find(|c| c.code == "citation_resolves")
                .unwrap()
                .status,
            "failed"
        );

        // Tamper staged digest -> staged_digest_matches must fail.
        let mut bad_digest = staged.clone();
        bad_digest.report_sha256 = "0".repeat(64);
        let res_digest =
            verify_staged_comparison("Compare policy revisions", &[left, right], &bad_digest);
        assert!(!res_digest.passed);
        assert_eq!(
            res_digest
                .checks
                .iter()
                .find(|c| c.code == "staged_digest_matches")
                .unwrap()
                .status,
            "failed"
        );
    }
}
