use std::collections::HashSet;
use std::path::PathBuf;

use apollo_core::wire::{round_trip_definition, try_parse_definition};
use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
struct ExampleCase {
    name: String,
    definition: String,
    valid: bool,
    value: Value,
}

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("contracts")
        .join("v1")
}

fn validator_for(definition: &str, schema: &Value) -> Validator {
    let defs = &schema["$defs"];
    let entry = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": format!("#/$defs/{definition}"),
        "$defs": defs,
    });
    Validator::new(&entry).unwrap_or_else(|e| panic!("compile {definition}: {e}"))
}

#[test]
fn contract_examples_match_schema_and_round_trip() {
    let root = contracts_dir();
    let schema: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("core.schema.json")).unwrap())
            .unwrap();
    let examples: Vec<ExampleCase> =
        serde_json::from_str(&std::fs::read_to_string(root.join("examples.json")).unwrap())
            .unwrap();

    let mut seen = HashSet::new();

    for case in examples {
        assert!(seen.insert(case.name.clone()), "duplicate {}", case.name);
        let validator = validator_for(&case.definition, &schema);
        let error = validator.iter_errors(&case.value).next();
        if case.valid {
            assert!(error.is_none(), "{}: {:?}", case.name, error);
            try_parse_definition(&case.definition, &case.value)
                .unwrap_or_else(|e| panic!("{} parse: {e}", case.name));
            let round = round_trip_definition(&case.definition, &case.value)
                .unwrap_or_else(|e| panic!("{} round-trip: {e}", case.name));
            assert_eq!(round, case.value, "{}", case.name);
            if case.definition == "ContentEnvelope" {
                let bytes = case.value["data"]["bytes"].as_str().unwrap();
                let digest = case.value["data"]["sha256"].as_str().unwrap();
                let decoded = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    bytes.as_bytes(),
                )
                .expect("base64");
                let actual = hex::encode(Sha256::digest(&decoded));
                assert_eq!(actual, digest);
            }
        } else {
            assert!(error.is_some(), "{} should fail schema", case.name);
        }
    }
}
