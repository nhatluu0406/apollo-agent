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

/// Upper bound on DP table cells (`mid_left * mid_right`) for exact LCS line diffing.
/// Above this threshold, the adapter falls back deterministically to replacing the
/// differing middle span while preserving exact order and multiplicity.
const MAX_LCS_CELLS: usize = 2_000_000;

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

/// Strictly parses a JSON payload, rejecting duplicate object keys and trailing data.
pub fn parse_json_strict_no_duplicate_keys(bytes: &[u8]) -> Result<Value, RunError> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = NoDuplicateKeysValue
        .deserialize(&mut de)
        .map_err(|e| RunError::InvalidRequest(format!("invalid JSON: {e}")))?;
    de.end()
        .map_err(|e| RunError::InvalidRequest(format!("trailing JSON data: {e}")))?;
    Ok(value)
}

/// Strictly parses a `DecisionResponse` JSON payload, rejecting duplicate keys,
/// unknown fields, and invalid action/option combinations.
pub fn parse_decision_response_json_strict(
    bytes: &[u8],
) -> Result<ValidatedDecisionResponse, RunError> {
    let value = parse_json_strict_no_duplicate_keys(bytes)?;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparisonSummary {
    pub shared_lines: usize,
    pub removed_lines: usize,
    pub added_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonDiffLine {
    pub line_number: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonDraft {
    pub summary: ComparisonSummary,
    pub removed: Vec<ComparisonDiffLine>,
    pub added: Vec<ComparisonDiffLine>,
    pub citations: Vec<Citation>,
}

/// Renders a canonical `# Comparison Report` `StagedComparison` from the runtime's
/// authoritative `goal` and pinned sources plus structured comparison findings.
/// Both the deterministic Core comparison adapter and structured-output provider adapters
/// share this single rendering implementation.
pub fn render_comparison_report(
    goal: &str,
    left: &PinnedSource,
    right: &PinnedSource,
    draft: ComparisonDraft,
) -> StagedComparison {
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
        draft.summary.shared_lines, draft.summary.removed_lines, draft.summary.added_lines
    ));
    md.push_str("\n## Differences\n\n");
    if draft.removed.is_empty() && draft.added.is_empty() {
        md.push_str("No textual differences between the two pinned revisions.\n");
    } else {
        for line in &draft.removed {
            md.push_str(&format!("- [L{}] {}\n", line.line_number, line.text));
        }
        for line in &draft.added {
            md.push_str(&format!("+ [L{}] {}\n", line.line_number, line.text));
        }
    }
    md.push_str("\n## Citations\n\n");
    for c in &draft.citations {
        md.push_str(&format!(
            "- [{}:L{}] {}\n",
            c.ref_id, c.line_number, c.excerpt
        ));
    }

    let report_bytes = md.into_bytes();
    let report_sha256 = sha256_hex(&report_bytes);
    StagedComparison {
        report_bytes,
        report_sha256,
        summary: draft.summary,
        citations: draft.citations,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedComparison {
    pub report_bytes: Vec<u8>,
    pub report_sha256: String,
    pub summary: ComparisonSummary,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerificationResult {
    pub passed: bool,
    pub checks: Vec<Check>,
    pub evidence: Vec<EvidenceRef>,
}

struct LineDiff<'a> {
    shared: usize,
    removed: Vec<(usize, &'a str)>,
    added: Vec<(usize, &'a str)>,
}

/// Computes a deterministic, bounded, order- and multiplicity-aware line diff between
/// `left_lines` and `right_lines` using prefix/suffix trimming + bounded LCS DP.
///
/// Line splitting uses Rust's `str::lines()` (normalizing `\r\n` and `\n` consistently).
fn diff_lines_ordered<'a>(left_lines: &[&'a str], right_lines: &[&'a str]) -> LineDiff<'a> {
    let mut prefix = 0usize;
    let min_len = left_lines.len().min(right_lines.len());
    while prefix < min_len && left_lines[prefix] == right_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (min_len - prefix)
        && left_lines[left_lines.len() - 1 - suffix] == right_lines[right_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_left = &left_lines[prefix..left_lines.len() - suffix];
    let mid_right = &right_lines[prefix..right_lines.len() - suffix];
    let m = mid_left.len();
    let n = mid_right.len();

    let mut shared = prefix + suffix;
    let mut removed = Vec::new();
    let mut added = Vec::new();

    if m == 0 && n == 0 {
        return LineDiff {
            shared,
            removed,
            added,
        };
    }

    if m.saturating_mul(n) > MAX_LCS_CELLS {
        for (i, line) in mid_left.iter().enumerate() {
            removed.push((prefix + i + 1, *line));
        }
        for (j, line) in mid_right.iter().enumerate() {
            added.push((prefix + j + 1, *line));
        }
        return LineDiff {
            shared,
            removed,
            added,
        };
    }

    // Bottom-up LCS table: dp[i * (n + 1) + j] = LCS length of mid_left[i..] and mid_right[j..].
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if mid_left[i] == mid_right[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < m && j < n {
        if mid_left[i] == mid_right[j] {
            shared += 1;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            removed.push((prefix + i + 1, mid_left[i]));
            i += 1;
        } else {
            added.push((prefix + j + 1, mid_right[j]));
            j += 1;
        }
    }
    while i < m {
        removed.push((prefix + i + 1, mid_left[i]));
        i += 1;
    }
    while j < n {
        added.push((prefix + j + 1, mid_right[j]));
        j += 1;
    }

    LineDiff {
        shared,
        removed,
        added,
    }
}

/// Deterministic Core comparison adapter. Stages an order- and multiplicity-aware Markdown
/// comparison report and exact source citations without performing any filesystem or network
/// side effects.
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

    let LineDiff {
        shared: shared_count,
        removed,
        added,
    } = diff_lines_ordered(&left_lines, &right_lines);
    let summary = ComparisonSummary {
        shared_lines: shared_count,
        removed_lines: removed.len(),
        added_lines: added.len(),
    };

    let mut citations = Vec::new();
    let mut seen_cite = HashSet::new();
    let mut push_cite = |ref_id: Uuid, source_id: &str, line_number: usize, excerpt: &str| {
        if seen_cite.insert((ref_id, line_number)) {
            citations.push(Citation {
                ref_id,
                source_id: source_id.to_string(),
                line_number,
                excerpt: excerpt.to_string(),
            });
        }
    };

    // Anchor citation from each pinned revision.
    let (left_line_no, left_excerpt) = first_citation_line(&left_lines);
    push_cite(left.ref_id, &left.source_id, left_line_no, left_excerpt);
    let (right_line_no, right_excerpt) = first_citation_line(&right_lines);
    push_cite(right.ref_id, &right.source_id, right_line_no, right_excerpt);

    // Add up to 3 diff-line citations per side for changed lines.
    for (line_no, line) in removed.iter().take(3) {
        if !line.trim().is_empty() {
            push_cite(left.ref_id, &left.source_id, *line_no, line);
        }
    }
    for (line_no, line) in added.iter().take(3) {
        if !line.trim().is_empty() {
            push_cite(right.ref_id, &right.source_id, *line_no, line);
        }
    }

    let draft = ComparisonDraft {
        summary,
        removed: removed
            .into_iter()
            .map(|(line_number, text)| ComparisonDiffLine {
                line_number,
                text: text.to_string(),
            })
            .collect(),
        added: added
            .into_iter()
            .map(|(line_number, text)| ComparisonDiffLine {
                line_number,
                text: text.to_string(),
            })
            .collect(),
        citations,
    };
    Ok(render_comparison_report(goal, left, right, draft))
}

fn first_citation_line<'a>(lines: &[&'a str]) -> (usize, &'a str) {
    for (idx, line) in lines.iter().enumerate() {
        if !line.trim().is_empty() {
            return (idx + 1, *line);
        }
    }
    (1, lines.first().copied().unwrap_or(""))
}

struct ParsedReportSections<'a> {
    summary_body: &'a str,
    differences_body: &'a str,
    citations_body: &'a str,
}

fn parse_report_sections<'a>(
    text: &'a str,
    goal: &str,
    pinned: &[PinnedSource],
) -> Option<ParsedReportSections<'a>> {
    let [left, right] = pinned else {
        return None;
    };
    let expected_sources = format!(
        "1. `{}` (ref: `{}`, sha256: `{}`)\n2. `{}` (ref: `{}`, sha256: `{}`)\n",
        left.source_id, left.ref_id, left.sha256, right.source_id, right.ref_id, right.sha256
    );
    let rest = text
        .strip_prefix("# Comparison Report\n\n## Goal\n\n")?
        .strip_prefix(goal)?
        .strip_prefix("\n\n## Sources\n\n")?
        .strip_prefix(&expected_sources)?
        .strip_prefix("\n## Summary\n\n")?;
    let (summary_body, rest) = rest.split_once("\n## Differences\n\n")?;
    let (differences_body, citations_body) = rest.split_once("\n## Citations\n\n")?;
    Some(ParsedReportSections {
        summary_body: summary_body.trim_end_matches('\n'),
        differences_body: differences_body.trim_end_matches('\n'),
        citations_body: citations_body.trim_end_matches('\n'),
    })
}

fn parse_summary_section(body: &str) -> Option<ComparisonSummary> {
    let lines: Vec<&str> = body.lines().collect();
    if lines.len() != 3 {
        return None;
    }
    let shared_lines = lines[0].strip_prefix("- Shared lines: ")?.parse().ok()?;
    let removed_lines = lines[1]
        .strip_prefix("- Removed from first revision: ")?
        .parse()
        .ok()?;
    let added_lines = lines[2]
        .strip_prefix("- Added in second revision: ")?
        .parse()
        .ok()?;
    Some(ComparisonSummary {
        shared_lines,
        removed_lines,
        added_lines,
    })
}

fn parse_diff_line<'a>(line: &'a str, prefix: &str) -> Option<(usize, &'a str)> {
    let rest = line.strip_prefix(prefix)?;
    let (num_str, text) = rest.split_once("] ")?;
    let line_no: usize = num_str.parse().ok()?;
    if line_no == 0 {
        return None;
    }
    Some((line_no, text))
}

fn verify_claims_against_pinned(
    left_lines: &[&str],
    right_lines: &[&str],
    sections: &ParsedReportSections<'_>,
    expected_summary: ComparisonSummary,
) -> bool {
    let Some(parsed_summary) = parse_summary_section(sections.summary_body) else {
        return false;
    };
    if parsed_summary != expected_summary {
        return false;
    }
    if left_lines.len().checked_sub(parsed_summary.removed_lines)
        != Some(parsed_summary.shared_lines)
        || right_lines.len().checked_sub(parsed_summary.added_lines)
            != Some(parsed_summary.shared_lines)
    {
        return false;
    }

    let diff_lines: Vec<&str> = sections.differences_body.split('\n').collect();
    if diff_lines.len() == 1
        && diff_lines[0] == "No textual differences between the two pinned revisions."
    {
        return parsed_summary.removed_lines == 0
            && parsed_summary.added_lines == 0
            && parsed_summary.shared_lines == left_lines.len()
            && left_lines == right_lines;
    }

    let mut removed_indices = Vec::new();
    let mut added_indices = Vec::new();
    let mut last_removed = 0usize;
    let mut last_added = 0usize;

    for line in diff_lines {
        if let Some((line_no, text)) = parse_diff_line(line, "- [L") {
            if line_no <= last_removed || line_no > left_lines.len() {
                return false;
            }
            if left_lines[line_no - 1] != text {
                return false;
            }
            last_removed = line_no;
            removed_indices.push(line_no - 1);
        } else if let Some((line_no, text)) = parse_diff_line(line, "+ [L") {
            if line_no <= last_added || line_no > right_lines.len() {
                return false;
            }
            if right_lines[line_no - 1] != text {
                return false;
            }
            last_added = line_no;
            added_indices.push(line_no - 1);
        } else {
            return false;
        }
    }

    if removed_indices.len() != parsed_summary.removed_lines
        || added_indices.len() != parsed_summary.added_lines
    {
        return false;
    }

    // Independently verify order- and multiplicity-preserving transformation:
    // removing the claimed deleted lines from `left_lines` must yield the EXACT SAME
    // ordered line sequence as removing the claimed added lines from `right_lines`,
    // and its length must equal `shared_lines`.
    let removed_set: HashSet<usize> = removed_indices.into_iter().collect();
    let added_set: HashSet<usize> = added_indices.into_iter().collect();
    let left_shared: Vec<&str> = left_lines
        .iter()
        .enumerate()
        .filter(|(idx, _)| !removed_set.contains(idx))
        .map(|(_, line)| *line)
        .collect();
    let right_shared: Vec<&str> = right_lines
        .iter()
        .enumerate()
        .filter(|(idx, _)| !added_set.contains(idx))
        .map(|(_, line)| *line)
        .collect();

    left_shared.len() == parsed_summary.shared_lines && left_shared == right_shared
}

fn parse_citation_line(line: &str) -> Option<(Uuid, usize, &str)> {
    let rest = line.strip_prefix("- [")?;
    let (ref_and_line, excerpt) = rest.split_once("] ")?;
    let (uuid_str, line_str) = ref_and_line.split_once(":L")?;
    let ref_id = Uuid::parse_str(uuid_str).ok()?;
    let line_no: usize = line_str.parse().ok()?;
    if line_no == 0 {
        return None;
    }
    Some((ref_id, line_no, excerpt))
}

/// Independent Core verifier. Parses the actual staged Markdown bytes and independently
/// validates:
/// 1. `pinned_revisions_valid`: pinned inputs are bounded UTF-8 with matching SHA-256 digests.
/// 2. `staged_digest_matches`: exact staged report bytes match `staged.report_sha256`.
/// 3. `report_structure_valid`: required sections, exact goal, and exact ordered source bindings.
/// 4. `comparison_claims_valid`: parsed Summary counts and Differences lines are mathematically
///    consistent with the original pinned inputs in both order and multiplicity (without invoking
///    the comparison adapter).
/// 5. `citation_resolves`: every citation in the staged Markdown and structured list resolves to
///    exact lines in the original pinned bytes and covers both sources.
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

    // Check 1: Pinned revisions valid.
    let revisions_ok = pinned.len() == 2
        && pinned[0].ref_id != pinned[1].ref_id
        && pinned
            .iter()
            .all(|p| validate_markdown_bytes(&p.bytes).is_ok() && sha256_hex(&p.bytes) == p.sha256);

    // Check 2: Staged digest matches exact bytes.
    let report_text = std::str::from_utf8(&staged.report_bytes).ok();
    let digest_ok = report_text.is_some()
        && !staged.report_bytes.is_empty()
        && sha256_hex(&staged.report_bytes) == staged.report_sha256;

    // Match the known goal and source bindings before parsing report sections.
    let parsed_sections = report_text.and_then(|text| parse_report_sections(text, goal, pinned));
    let structure_ok = parsed_sections.is_some();

    // Check 4: Independent verification of Summary counts and Differences lines against pinned bytes.
    let claims_ok = match (&parsed_sections, revisions_ok) {
        (Some(sec), true) => {
            let left_lines: Vec<&str> = std::str::from_utf8(&pinned[0].bytes)
                .map(|s| s.lines().collect())
                .unwrap_or_default();
            let right_lines: Vec<&str> = std::str::from_utf8(&pinned[1].bytes)
                .map(|s| s.lines().collect())
                .unwrap_or_default();
            verify_claims_against_pinned(&left_lines, &right_lines, sec, staged.summary)
        }
        _ => false,
    };

    // Check 5: Independent citation resolution from both staged Markdown and structured citations.
    let citations_ok = match (&parsed_sections, revisions_ok) {
        (Some(sec), true) if !staged.citations.is_empty() => {
            let md_lines: Vec<&str> = sec.citations_body.split('\n').collect();
            let mut md_cited_refs = HashSet::new();
            let md_ok = !md_lines.is_empty()
                && md_lines.iter().all(|line| {
                    let Some((ref_id, line_no, excerpt)) = parse_citation_line(line) else {
                        return false;
                    };
                    let Some(src) = by_ref.get(&ref_id) else {
                        return false;
                    };
                    let Ok(src_text) = std::str::from_utf8(&src.bytes) else {
                        return false;
                    };
                    let Some(actual) = src_text.lines().nth(line_no - 1) else {
                        return false;
                    };
                    if actual != excerpt {
                        return false;
                    }
                    md_cited_refs.insert(ref_id);
                    true
                })
                && pinned.iter().all(|p| md_cited_refs.contains(&p.ref_id));

            let mut struct_cited_refs = HashSet::new();
            let struct_ok = staged.citations.iter().all(|c| {
                let Some(src) = by_ref.get(&c.ref_id) else {
                    return false;
                };
                let Ok(src_text) = std::str::from_utf8(&src.bytes) else {
                    return false;
                };
                if c.line_number == 0 {
                    return false;
                }
                let Some(actual) = src_text.lines().nth(c.line_number - 1) else {
                    return false;
                };
                if actual != c.excerpt {
                    return false;
                }
                let expected_line = format!("- [{}:L{}] {}", c.ref_id, c.line_number, c.excerpt);
                if !md_lines.contains(&expected_line.as_str()) {
                    return false;
                }
                struct_cited_refs.insert(c.ref_id);
                true
            }) && pinned.iter().all(|p| struct_cited_refs.contains(&p.ref_id));

            md_ok && struct_ok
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
            code: "comparison_claims_valid".into(),
            status: if claims_ok { "passed" } else { "failed" }.into(),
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

    let passed = revisions_ok && citations_ok && structure_ok && claims_ok && digest_ok;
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
    fn comparison_handles_duplicate_removal_reordering_and_identical_text() {
        // 1. Duplicate removal: two identical lines vs one line -> 1 shared, 1 removed, 0 added.
        let left_dup = sample_pin("old", 0, b"Rule A\nRule A\n");
        let right_dup = sample_pin("new", 1, b"Rule A\n");
        let staged_dup = compare_pinned_sources("Duplicate check", &left_dup, &right_dup).unwrap();
        assert_eq!(
            staged_dup.summary,
            ComparisonSummary {
                shared_lines: 1,
                removed_lines: 1,
                added_lines: 0,
            }
        );
        let md_dup = std::str::from_utf8(&staged_dup.report_bytes).unwrap();
        assert!(md_dup.contains("- Shared lines: 1"));
        assert!(md_dup.contains("- Removed from first revision: 1"));
        assert!(md_dup.contains("- [L2] Rule A"));
        assert!(
            verify_staged_comparison("Duplicate check", &[left_dup, right_dup], &staged_dup).passed
        );

        // 2. Reordering: [A, B] vs [B, A] -> 1 shared, 1 removed, 1 added (NOT equal!).
        let left_ord = sample_pin("old", 0, b"Alpha\nBeta\n");
        let right_ord = sample_pin("new", 1, b"Beta\nAlpha\n");
        let staged_ord = compare_pinned_sources("Order check", &left_ord, &right_ord).unwrap();
        assert_eq!(
            staged_ord.summary,
            ComparisonSummary {
                shared_lines: 1,
                removed_lines: 1,
                added_lines: 1,
            }
        );
        let md_ord = std::str::from_utf8(&staged_ord.report_bytes).unwrap();
        assert!(!md_ord.contains("No textual differences"));
        assert!(
            verify_staged_comparison("Order check", &[left_ord, right_ord], &staged_ord).passed
        );

        // 3. Unchanged text (including CRLF vs LF normalization) -> 0 diffs, passes verification.
        let left_same = sample_pin("old", 0, b"# Title\r\nLine 1\r\n");
        let right_same = sample_pin("new", 1, b"# Title\nLine 1\n");
        let staged_same = compare_pinned_sources("Same check", &left_same, &right_same).unwrap();
        assert_eq!(
            staged_same.summary,
            ComparisonSummary {
                shared_lines: 2,
                removed_lines: 0,
                added_lines: 0,
            }
        );
        let md_same = std::str::from_utf8(&staged_same.report_bytes).unwrap();
        assert!(md_same.contains("No textual differences between the two pinned revisions."));
        assert!(
            verify_staged_comparison("Same check", &[left_same, right_same], &staged_same).passed
        );
    }

    #[test]
    fn verifier_preserves_heading_text_and_exact_source_excerpts() {
        let goal = "Compare these excerpts:\n\n## Sources\n\nCheck both revisions.";
        let left = sample_pin("old\n\n## Summary\n\ncopy", 0, b"Original\r");
        let right = sample_pin("new", 1, b"Updated\n");
        let staged = compare_pinned_sources(goal, &left, &right).unwrap();
        let verified = verify_staged_comparison(goal, &[left, right], &staged);
        assert!(
            verified.passed,
            "verification failed: {:?}",
            verified.checks
        );
    }

    #[test]
    fn verifier_rejects_rehashed_false_summary_or_false_diff_and_tampered_citation_or_digest() {
        let left = sample_pin("old", 0, b"# Policy\nRule A: 30 days\nRule B: TLS\n");
        let right = sample_pin("new", 1, b"# Policy\nRule A: 60 days\nRule B: TLS\n");
        let staged = compare_pinned_sources("Compare policy revisions", &left, &right).unwrap();
        let res = verify_staged_comparison(
            "Compare policy revisions",
            &[left.clone(), right.clone()],
            &staged,
        );
        assert!(res.passed, "expected checks to pass: {:?}", res.checks);

        // 1. Rehashed fabricated Summary count (Shared lines: 2 -> 999) MUST FAIL!
        let mut bad_summary = staged.clone();
        let mutated_md = std::str::from_utf8(&bad_summary.report_bytes)
            .unwrap()
            .replace("- Shared lines: 2", "- Shared lines: 999");
        bad_summary.report_bytes = mutated_md.into_bytes();
        bad_summary.report_sha256 = sha256_hex(&bad_summary.report_bytes);
        bad_summary.summary.shared_lines = 999;
        let res_sum = verify_staged_comparison(
            "Compare policy revisions",
            &[left.clone(), right.clone()],
            &bad_summary,
        );
        assert!(!res_sum.passed);
        assert_eq!(
            res_sum
                .checks
                .iter()
                .find(|c| c.code == "comparison_claims_valid")
                .unwrap()
                .status,
            "failed"
        );
        assert_eq!(
            res_sum
                .checks
                .iter()
                .find(|c| c.code == "staged_digest_matches")
                .unwrap()
                .status,
            "passed"
        );

        // 2. Rehashed fabricated Differences line MUST FAIL!
        let mut bad_diff = staged.clone();
        let mutated_diff_md = std::str::from_utf8(&bad_diff.report_bytes)
            .unwrap()
            .replace("+ [L2] Rule A: 60 days", "+ [L2] Fabricated rule");
        bad_diff.report_bytes = mutated_diff_md.into_bytes();
        bad_diff.report_sha256 = sha256_hex(&bad_diff.report_bytes);
        let res_diff = verify_staged_comparison(
            "Compare policy revisions",
            &[left.clone(), right.clone()],
            &bad_diff,
        );
        assert!(!res_diff.passed);
        assert_eq!(
            res_diff
                .checks
                .iter()
                .find(|c| c.code == "comparison_claims_valid")
                .unwrap()
                .status,
            "failed"
        );

        // 3. Tampered citation excerpt -> citation_resolves must fail.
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

        // 4. Tampered staged digest -> staged_digest_matches must fail.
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
