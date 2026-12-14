"""Validate the independent Core v1 schema and positive/negative examples."""

import base64
import hashlib
import json
from pathlib import Path

from jsonschema import Draft202012Validator


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)


def main():
    contracts = Path(__file__).resolve().parents[1] / "contracts" / "v1"
    schema = read_json(contracts / "core.schema.json")
    examples = read_json(contracts / "examples.json")
    Draft202012Validator.check_schema(schema)
    definitions = schema["$defs"]
    seen_names = set()
    counts = {True: 0, False: 0}
    for case in examples:
        name = case["name"]
        definition = case["definition"]
        expected = case["valid"]
        if name in seen_names or definition not in definitions or type(expected) is not bool:
            raise ValueError(f"invalid example metadata: {name}")
        seen_names.add(name)
        validator = Draft202012Validator(
            {**schema, "$ref": f"#/$defs/{definition}"},
            format_checker=Draft202012Validator.FORMAT_CHECKER,
        )
        value = case["value"]
        error = next(validator.iter_errors(value), None)
        if (error is None) != expected:
            reason = error.message if error else "accepted a negative example"
            raise ValueError(f"{name}: {reason}")
        if expected and definition == "ContentEnvelope":
            data = value["data"]
            content = base64.b64decode(data["bytes"], validate=True)
            if hashlib.sha256(content).hexdigest() != data["sha256"]:
                raise ValueError(f"{name}: content digest mismatch")
        counts[expected] += 1
    if not all(counts.values()):
        raise ValueError("expected both positive and negative examples")
    print(f"Core contract: {counts[True]} valid and {counts[False]} rejected examples")


if __name__ == "__main__":
    main()
