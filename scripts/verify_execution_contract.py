"""Validate the X1.1 draft shared execution schema, examples, and v1.0 compatibility."""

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


def make_validator(schema, definition):
    return Draft202012Validator(
        {**schema, "$ref": f"#/$defs/{definition}"},
        format_checker=Draft202012Validator.FORMAT_CHECKER,
    )


def main():
    contracts = Path(__file__).resolve().parents[1] / "contracts" / "v1"
    schema = read_json(contracts / "execution.draft.schema.json")
    examples = read_json(contracts / "execution.draft.examples.json")
    core_examples = read_json(contracts / "examples.json")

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
        validator = make_validator(schema, definition)
        error = next(validator.iter_errors(case["value"]), None)
        if (error is None) != expected:
            reason = error.message if error else "accepted a negative example"
            raise ValueError(f"{name}: {reason}")
        counts[expected] += 1

    if not all(counts.values()):
        raise ValueError("expected both positive and negative draft examples")

    # Verify backward compatibility of frozen v1.0 examples against v1.1 draft definitions.
    compat_checked = 0
    for case in core_examples:
        if not case["valid"]:
            continue
        defn = case["definition"]
        if defn == "Submit":
            v = make_validator(schema, "SubmitV11")
            err = next(v.iter_errors(case["value"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Submit/{case['name']}: {err.message}")
            compat_checked += 1
        elif defn == "SnapshotEnvelope":
            v = make_validator(schema, "SnapshotV11")
            err = next(v.iter_errors(case["value"]["data"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Snapshot/{case['name']}: {err.message}")
            compat_checked += 1
        elif defn == "Event":
            v = make_validator(schema, "EventV11")
            err = next(v.iter_errors(case["value"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Event/{case['name']}: {err.message}")
            compat_checked += 1

    if compat_checked == 0:
        raise ValueError("no legacy core examples were checked for compatibility")

    print(
        f"Execution draft contract: {counts[True]} valid, {counts[False]} rejected, "
        f"{compat_checked} legacy v1.0 examples compatible"
    )


if __name__ == "__main__":
    main()
