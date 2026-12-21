//! FD1.1: every documents example matches the schema for its stated reason, every accepted example
//! round-trips through `apollo_core::documents`, and the Rust semantic rules agree with the verifier.

use std::collections::HashSet;
use std::path::PathBuf;

use apollo_core::documents::{check_semantics, round_trip};
use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExampleCase {
    name: String,
    definition: String,
    valid: bool,
    #[serde(default)]
    rejects: Option<String>,
    value: Value,
}

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("contracts")
        .join("v1")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(contracts_dir().join(name)).unwrap()
}

fn validator_for(definition: &str, schema: &Value) -> Validator {
    let entry = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": format!("#/$defs/{definition}"),
        "$defs": &schema["$defs"],
    });
    jsonschema::options()
        .should_validate_formats(true)
        .build(&entry)
        .unwrap_or_else(|e| panic!("compile {definition}: {e}"))
}

#[test]
fn documents_examples_match_schema_semantics_and_round_trip() {
    let schema: Value = serde_json::from_str(&read("documents.schema.json")).unwrap();
    let examples: Vec<ExampleCase> =
        serde_json::from_str(&read("documents.examples.json")).unwrap();
    let mut seen = HashSet::new();
    let (mut accepted, mut rejected) = (0, 0);

    for case in examples {
        assert!(seen.insert(case.name.clone()), "duplicate {}", case.name);
        let schema_error = validator_for(&case.definition, &schema)
            .iter_errors(&case.value)
            .next()
            .map(|e| e.to_string());
        match (case.valid, case.rejects.as_deref()) {
            (true, None) => {
                assert!(schema_error.is_none(), "{}: {schema_error:?}", case.name);
                check_semantics(&case.definition, &case.value)
                    .unwrap_or_else(|e| panic!("{} semantics: {e}", case.name));
                let round = round_trip(&case.definition, &case.value)
                    .unwrap_or_else(|e| panic!("{} round-trip: {e}", case.name));
                assert_eq!(round, case.value, "{}", case.name);
                accepted += 1;
            }
            (false, Some("schema")) => {
                assert!(
                    schema_error.is_some(),
                    "{} should fail the schema",
                    case.name
                );
                rejected += 1;
            }
            (false, Some("semantic")) => {
                assert!(schema_error.is_none(), "{}: {schema_error:?}", case.name);
                assert!(
                    check_semantics(&case.definition, &case.value).is_err(),
                    "{} should fail the semantic rules",
                    case.name
                );
                rejected += 1;
            }
            other => panic!("{}: invalid metadata {other:?}", case.name),
        }
    }
    assert!(accepted > 0 && rejected > 0);
}

#[test]
fn request_bodies_reject_unknown_fields_in_rust() {
    for (definition, value) in [
        (
            "SelectWorkspace",
            serde_json::json!({"target": {"kind": "portable_default"}, "mode": "create",
                               "expected_binding_rev": 0, "adopt": true}),
        ),
        (
            "RestoreRevision",
            serde_json::json!({"revision": 1, "expected_parent": 2, "path": "a.md"}),
        ),
        (
            "WorkspaceMarker",
            serde_json::json!({"format": "apollo.workspace", "format_version": 1,
                "workspace_id": "4f6c2a91-7d3e-4b8a-9c21-5e0f3a7b6d10",
                "profile_id": "11111111-2222-4333-8444-555555555555",
                "copy_id": "a3e8c1f2-5b7d-4e90-8a16-2c4f6e8a0b3d", "state": "bound",
                "operation_id": null, "written_at": "2026-12-22T09:30:00Z", "bearer_token": "x"}),
        ),
    ] {
        assert!(round_trip(definition, &value).is_err(), "{definition}");
    }
}
