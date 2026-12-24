//! R1.0a: every profile backup example matches the schema for its stated reason, every accepted
//! example round-trips through `apollo_core::backup`, and the Rust semantic rules agree with the
//! verifier.

use std::collections::HashSet;
use std::path::PathBuf;

use apollo_core::backup::{check_semantics, round_trip};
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

fn read(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/v1")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn validator_for(definition: &str, schema: &Value, documents: &Value) -> Validator {
    let entry = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": format!("#/$defs/{definition}"),
        "$defs": &schema["$defs"],
    });
    let resource = jsonschema::Resource::from_contents(documents.clone()).unwrap();
    jsonschema::options()
        .should_validate_formats(true)
        .with_resource(
            "https://apollo.local/contracts/v1/documents.schema.json",
            resource,
        )
        .build(&entry)
        .unwrap_or_else(|e| panic!("compile {definition}: {e}"))
}

#[test]
fn profile_backup_examples_match_schema_semantics_and_round_trip() {
    let schema = read("profile-backup.schema.json");
    let documents = read("documents.schema.json");
    let examples: Vec<ExampleCase> =
        serde_json::from_value(read("profile-backup.examples.json")).unwrap();
    let mut seen = HashSet::new();
    let (mut accepted, mut rejected) = (0, 0);
    for case in examples {
        assert!(seen.insert(case.name.clone()), "duplicate {}", case.name);
        let schema_error = validator_for(&case.definition, &schema, &documents)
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
fn the_manifest_rejects_unknown_fields_and_escaping_paths() {
    use apollo_core::backup::backup_path_ok;
    for bad in [
        "credentials/c.bin",
        "logs/a.log",
        "evidence/../x",
        "evidence\\x",
        "/state.sqlite",
        "C:/x",
        "evidence/",
        "workspace/objects",
        "evidence/a./b",
        "runtime/owner.lock",
        "profile.json",
    ] {
        assert!(!backup_path_ok(bad), "{bad}");
    }
    assert!(backup_path_ok("evidence/run/a.md"));
    let mut manifest = read("profile-backup.examples.json")
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "manifest_portable")
        .unwrap()["value"]
        .clone();
    manifest["owner_sid"] = Value::String("S-1-5-21-0".into());
    assert!(round_trip("ProfileBackupManifest", &manifest).is_err());
}
