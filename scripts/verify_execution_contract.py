"""Validate the X1.1 draft shared execution schema, examples, and bidirectional v1.0 compatibility."""

import json
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource


CORE_URI = "https://apollo.local/contracts/v1/core.schema.json"
EXEC_URI = "https://apollo.local/contracts/v1/execution.draft.schema.json"


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)


def make_validator(schema, definition, registry):
    return Draft202012Validator(
        {**schema, "$ref": f"#/$defs/{definition}"},
        registry=registry,
        format_checker=Draft202012Validator.FORMAT_CHECKER,
    )


def main():
    contracts = Path(__file__).resolve().parents[1] / "contracts" / "v1"
    core_schema = read_json(contracts / "core.schema.json")
    exec_schema = read_json(contracts / "execution.draft.schema.json")
    exec_examples = read_json(contracts / "execution.draft.examples.json")
    core_examples = read_json(contracts / "examples.json")

    Draft202012Validator.check_schema(core_schema)
    Draft202012Validator.check_schema(exec_schema)

    registry = Registry().with_resources(
        [
            (CORE_URI, Resource.from_contents(core_schema)),
            (EXEC_URI, Resource.from_contents(exec_schema)),
        ]
    )

    definitions = exec_schema["$defs"]
    seen_names = set()
    counts = {True: 0, False: 0}
    forward_compat_checked = 0

    for case in exec_examples:
        name = case["name"]
        definition = case["definition"]
        expected = case["valid"]
        if name in seen_names or definition not in definitions or type(expected) is not bool:
            raise ValueError(f"invalid example metadata: {name}")
        seen_names.add(name)
        validator = make_validator(exec_schema, definition, registry)
        value = case["value"]
        error = next(validator.iter_errors(value), None)
        if (error is None) != expected:
            reason = error.message if error else "accepted a negative example"
            raise ValueError(f"{name}: {reason}")
        counts[expected] += 1

        # Direction 2 (v1.1 -> v1.0): verify selected-run reads/events/errors satisfy frozen Core v1.0.
        if expected:
            if definition == "SnapshotV11":
                core_snap = make_validator(core_schema, "Snapshot", registry)
                projected = {k: v for k, v in value.items() if k != "execution"}
                for label, payload in (("raw", value), ("v1.0-projected", projected)):
                    err = next(core_snap.iter_errors(payload), None)
                    if err is not None:
                        raise ValueError(f"v1.0 read compat Snapshot/{name} ({label}): {err.message}")
                    forward_compat_checked += 1
            elif definition == "Event":
                core_evt = make_validator(core_schema, "Event", registry)
                err = next(core_evt.iter_errors(value), None)
                if err is not None:
                    raise ValueError(f"v1.0 watch compat Event/{name}: {err.message}")
                forward_compat_checked += 1
            elif definition == "ErrorEnvelopeV11":
                core_err = make_validator(core_schema, "ErrorEnvelope", registry)
                err = next(core_err.iter_errors(value), None)
                if err is not None:
                    raise ValueError(f"v1.0 error compat ErrorEnvelope/{name}: {err.message}")
                forward_compat_checked += 1

    if not all(counts.values()):
        raise ValueError("expected both positive and negative draft examples")

    # Direction 1 (v1.0 -> v1.1): verify frozen v1.0 examples validate against v1.1 draft definitions.
    legacy_compat_checked = 0
    for case in core_examples:
        if not case["valid"]:
            continue
        defn = case["definition"]
        if defn == "Submit":
            v = make_validator(exec_schema, "SubmitV11", registry)
            err = next(v.iter_errors(case["value"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Submit/{case['name']}: {err.message}")
            legacy_compat_checked += 1
        elif defn == "SnapshotEnvelope":
            v = make_validator(exec_schema, "SnapshotV11", registry)
            err = next(v.iter_errors(case["value"]["data"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Snapshot/{case['name']}: {err.message}")
            legacy_compat_checked += 1
        elif defn == "Event":
            v = make_validator(exec_schema, "Event", registry)
            err = next(v.iter_errors(case["value"]), None)
            if err is not None:
                raise ValueError(f"legacy compat Event/{case['name']}: {err.message}")
            legacy_compat_checked += 1

    if legacy_compat_checked == 0 or forward_compat_checked == 0:
        raise ValueError("bidirectional compatibility checks did not execute")

    print(
        f"Execution draft contract: {counts[True]} valid, {counts[False]} rejected, "
        f"{legacy_compat_checked} v1.0->v1.1 and {forward_compat_checked} v1.1->v1.0 checks passed"
    )


if __name__ == "__main__":
    main()
