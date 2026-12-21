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
    verify_documents(contracts)


def decoded_digest(value):
    return hashlib.sha256(base64.b64decode(value["bytes"], validate=True)).hexdigest()


def revision_evidence_ok(item):
    return item.get("kind") != "document_revision" or item["sha256"] == item["origin"]["sha256"]


def parent_ok(value):
    revision, parent = value["revision"], value["parent_revision"]
    return parent is None if revision == 1 else parent == revision - 1


def documents_semantic_error(definition, value):
    """FD1.1 rules that JSON Schema cannot express (contracts/v1/documents.md section 9)."""
    if definition == "Revision":
        if not parent_ok(value):
            return "parent_revision must be revision - 1, or null for revision 1"
        restored = value["restored_from"]
        if restored is not None and restored >= value["revision"]:
            return "restored_from must precede the revision"
        anchors = [section["anchor"] for section in value["sections"] or []]
        if len(anchors) != len(set(anchors)):
            return "section anchors must be unique"
        if not all(revision_evidence_ok(item) for item in value["evidence"]):
            return "document_revision evidence must carry its origin digest"
    elif definition == "RevisionReceipt":
        if not parent_ok(value):
            return "parent_revision must be revision - 1, or null for revision 1"
        edit = value["external_edit_recorded"]
        if edit is not None and edit >= value["revision"]:
            return "external_edit_recorded must precede the revision"
    elif definition == "DocumentEvidenceRef":
        if not revision_evidence_ok(value):
            return "document_revision evidence must carry its origin digest"
    elif definition == "WorkspaceStatus":
        copies = [entry["copy_id"] for entry in value["previous"]]
        if len(copies) != len(set(copies)) or value["copy_id"] in copies:
            return "previous bindings must name distinct copies other than the current one"
    elif definition == "BackupPlan":
        if value["requires_review"] != (value["kind"] == "external"):
            return "only an external workspace backup requires size review"
    elif definition in ("CreateDocument", "WriteRevision", "RevisionContent"):
        if decoded_digest(value) != value["sha256"]:
            return "sha256 must match the decoded bytes"
    elif definition == "RestoreRevision":
        if value["revision"] >= value["expected_parent"]:
            return "restore must name an earlier revision than the head"
    return None


def verify_documents(contracts):
    schema = read_json(contracts / "documents.schema.json")
    examples = read_json(contracts / "documents.examples.json")
    Draft202012Validator.check_schema(schema)
    definitions = schema["$defs"]
    seen_names = set()
    counts = {True: 0, False: 0}
    covered = set()
    for case in examples:
        name = case["name"]
        definition = case["definition"]
        expected = case["valid"]
        rejects = case.get("rejects")
        if (
            name in seen_names
            or definition not in definitions
            or type(expected) is not bool
            or (expected and rejects is not None)
            or (not expected and rejects not in ("schema", "semantic"))
        ):
            raise ValueError(f"invalid documents example metadata: {name}")
        seen_names.add(name)
        validator = Draft202012Validator(
            {**schema, "$ref": f"#/$defs/{definition}"},
            format_checker=Draft202012Validator.FORMAT_CHECKER,
        )
        error = next(validator.iter_errors(case["value"]), None)
        if expected or rejects == "semantic":
            if error is not None:
                raise ValueError(f"{name}: {error.message}")
            semantic = documents_semantic_error(definition, case["value"])
            if expected and semantic is not None:
                raise ValueError(f"{name}: {semantic}")
            if not expected and semantic is None:
                raise ValueError(f"{name}: accepted a semantic negative example")
        elif error is None:
            raise ValueError(f"{name}: accepted a schema negative example")
        counts[expected] += 1
        if expected:
            covered.add(definition)
    required = {
        "WorkspaceStatus", "WorkspaceCandidate", "SelectWorkspace", "LocateWorkspace", "RelocateWorkspace",
        "WorkspaceSelection", "WorkspaceOperation", "BackupPlan", "CreateBackup", "RestoreWorkspace",
        "BackupManifest", "WorkspaceMarker", "Collection", "Document", "Revision", "RevisionRef",
        "DocumentEvidenceRef", "CreateDocument", "WriteRevision", "RestoreRevision", "RevisionReceipt",
        "RevisionContent", "RevisionPage", "DocumentPage", "LinkEdge", "EdgeList", "DocumentsError",
    }
    missing = sorted(required - covered)
    if missing:
        raise ValueError(f"documents examples lack an accepted case for: {', '.join(missing)}")
    print(f"Documents contract: {counts[True]} valid and {counts[False]} rejected examples")


if __name__ == "__main__":
    main()
