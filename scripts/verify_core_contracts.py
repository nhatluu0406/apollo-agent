"""Validate the independent Core v1 schema and positive/negative examples."""

import base64
import hashlib
import json
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource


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
    verify_workflows(contracts)
    verify_profile_backup(contracts)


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
    required = {
        "WorkspaceStatus", "WorkspaceCandidate", "SelectWorkspace", "LocateWorkspace", "RelocateWorkspace",
        "WorkspaceSelection", "WorkspaceOperation", "BackupPlan", "CreateBackup", "RestoreWorkspace",
        "BackupManifest", "WorkspaceMarker", "Collection", "Document", "Revision", "RevisionRef",
        "DocumentEvidenceRef", "CreateDocument", "WriteRevision", "RestoreRevision", "RevisionReceipt",
        "RevisionContent", "RevisionPage", "DocumentPage", "LinkEdge", "EdgeList", "DocumentsError",
    }
    schema = read_json(contracts / "documents.schema.json")
    examples = read_json(contracts / "documents.examples.json")
    counts = verify_examples(
        "documents", schema, examples, documents_semantic_error, required, Registry()
    )
    print(f"Documents contract: {counts[True]} valid and {counts[False]} rejected examples")


def workflows_semantic_error(definition, value):
    """WF1.0 rules that JSON Schema cannot express (contracts/v1/workflows.md section 9)."""
    if definition == "SubmitWorkflow":
        workflow = value.get("workflow", {"kind": "comparison"})
        if workflow["kind"] == "reviewed_report":
            if "execution" in value:
                return "a reviewed report carries its profiles in the workflow, not in execution"
            if workflow["writer"]["profile_id"] == workflow["reviewer"]["profile_id"]:
                return "the writer and reviewer profiles must differ"
    elif definition == "WriterDraft":
        claims = [finding["claim_id"] for finding in value["findings"]]
        cited = [citation["citation_id"] for citation in value["citations"]]
        if len(claims) != len(set(claims)) or len(cited) != len(set(cited)):
            return "claim and citation identifiers must be unique"
        used = {ref for finding in value["findings"] for ref in finding["citations"]}
        if not used <= set(cited):
            return "a finding cites an undefined citation"
        if used != set(cited):
            return "every citation must be cited"
        for citation in value["citations"]:
            if not 0 <= citation["line_end"] - citation["line_start"] <= 19:
                return "a citation spans 1 to 20 lines"
    elif definition == "ReviewVerdict":
        claims = [claim["claim_id"] for claim in value["claims"]]
        if len(claims) != len(set(claims)):
            return "each claim is judged once"
        supported = all(claim["support"] == "supported" for claim in value["claims"])
        if (value["verdict"] == "approve") != supported:
            return "approve exactly when every claim is supported"
    elif definition == "StepReceipt":
        return step_error(value)
    elif definition == "ReviewedReportRun":
        steps = value["steps"]
        if [step["step"] for step in steps] != ["write", "review"]:
            return "steps are write, then review"
        for step in steps:
            error = step_error(step)
            if error:
                return error
        write, review = steps
        consumes = review["consumes"]
        if consumes is not None and (
            write["state"] != "succeeded"
            or consumes["receipt_sha256"] != write["receipt_sha256"]
            or consumes["output_sha256"] != write["output_sha256"]
        ):
            return "the review step consumes the exact write receipt and draft"
        pinned = {item["destination_id"] for item in value["destinations"]}
        if {step["destination_id"] for step in steps} != pinned:
            return "the pinned destinations are exactly the steps' destinations"
        published = value["published"]
        if published is not None:
            if not value["checks"] or any(check["status"] != "passed" for check in value["checks"]):
                return "publication needs every check passed"
            if value["verdict"] != "approve":
                return "publication needs an approve verdict"
            if published["revision"] != 1 or published["sha256"] != write["output_sha256"]:
                return "publication is revision 1 of the exact checked draft"
    elif definition == "PublicationReceipt":
        if value["published"]["revision"] != 1:
            return "the workflow publishes revision 1 only"
        refs = [item["ref_id"] for item in value["evidence"]]
        if len(refs) != len(set(refs)):
            return "evidence references are distinct"
        sources = {item["ref_id"] for item in value["evidence"] if item["kind"] == "source_snapshot"}
        if set(value["derived_from"]) != sources:
            return "derived_from lists exactly the pinned source snapshots"
        if sum(item["kind"] == "check_input" for item in value["evidence"]) != 1:
            return "the evidence holds the review verdict once"
    return None


def step_error(step):
    if step["step"] == "write" and step["consumes"] is not None:
        return "the write step consumes nothing"
    if step["step"] == "review" and (step["consumes"] is None) != (step["input_sha256"] is None):
        return "a review step with an input names the write step it consumes, and only then"
    return None


def verify_workflows(contracts):
    required = {
        "WorkflowSelection", "SubmitWorkflow", "WriterDraft", "ReviewVerdict", "StepReceipt",
        "ReviewedReportRun", "PublicationReceipt",
    }
    resources = [
        (contracts / name)
        for name in ("documents.schema.json", "execution.draft.schema.json")
    ]
    registry = Registry().with_resources(
        (read_json(path)["$id"], Resource.from_contents(read_json(path))) for path in resources
    )
    schema = read_json(contracts / "workflows.schema.json")
    examples = read_json(contracts / "workflows.examples.json")
    counts = verify_examples(
        "workflows", schema, examples, workflows_semantic_error, required, registry
    )
    print(f"Workflows contract: {counts[True]} valid and {counts[False]} rejected examples")


def verify_examples(label, schema, examples, semantic_error, required, registry):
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
            raise ValueError(f"invalid {label} example metadata: {name}")
        seen_names.add(name)
        validator = Draft202012Validator(
            {**schema, "$ref": f"#/$defs/{definition}"},
            format_checker=Draft202012Validator.FORMAT_CHECKER,
            registry=registry,
        )
        error = next(validator.iter_errors(case["value"]), None)
        if expected or rejects == "semantic":
            if error is not None:
                raise ValueError(f"{name}: {error.message}")
            semantic = semantic_error(definition, case["value"])
            if expected and semantic is not None:
                raise ValueError(f"{name}: {semantic}")
            if not expected and semantic is None:
                raise ValueError(f"{name}: accepted a semantic negative example")
        elif error is None:
            raise ValueError(f"{name}: accepted a schema negative example")
        counts[expected] += 1
        if expected:
            covered.add(definition)
    missing = sorted(required - covered)
    if missing:
        raise ValueError(f"{label} examples lack an accepted case for: {', '.join(missing)}")
    return counts


def profile_backup_semantic_error(definition, value):
    """R1.0a rules that JSON Schema cannot express (contracts/v1/profile-backup.md section 5)."""
    if definition == "ProfileBackupPlan":
        ws = value["workspace"]
        external_included = ws["state"] == "included" and ws["kind"] == "external"
        if value["requires_review"] != external_included:
            return "only an included external workspace requires size review"
        if value["bytes"] != value["profile_bytes"] + ws["bytes"]:
            return "bytes is the profile part plus the workspace part"
        if ws["state"] == "unselected" and (
            ws["kind"] is not None or ws["workspace_id"] is not None or ws["bytes"] != 0
        ):
            return "an unselected workspace has no kind, identity or bytes"
        if ws["state"] != "unselected" and (ws["kind"] is None or ws["workspace_id"] is None):
            return "a bound workspace names its kind and identity"
        if ws["state"] == "not_included" and ws["kind"] == "portable_default":
            return "the portable default workspace is always included"
    elif definition == "ProfileBackupManifest":
        paths = [item["path"] for item in value["files"]]
        if len({path.lower() for path in paths}) != len(paths):
            return "paths are unique case-insensitively"
        if paths.count("state.sqlite") != 1:
            return "the manifest lists the store snapshot exactly once"
        has_workspace = any(path.startswith("workspace/") for path in paths)
        if has_workspace and value["workspace"]["state"] != "included":
            return "workspace files appear only when the workspace is included"
        for item in value["files"]:
            path = item["path"]
            if path.startswith("workspace/objects/"):
                parts = path.split("/")
                if len(parts) != 4 or parts[3] != item["sha256"] or parts[2] != item["sha256"][:2]:
                    return "an object is stored under its own digest"
    elif definition == "ProfileBackupOperation":
        state = value["state"]
        if state == "committed" and (
            value["phase"] != "done"
            or value["bytes_done"] != value["bytes_total"]
            or value["error"] is not None
            or value["finished_at"] is None
        ):
            return "a committed backup is done, complete and has no error"
        if state == "failed" and (value["error"] is None or value["finished_at"] is None):
            return "a failed backup names its error"
        if state == "running" and (value["error"] is not None or value["finished_at"] is not None):
            return "a running backup has neither an error nor a finish time"
    return None


def verify_profile_backup(contracts):
    required = {
        "ProfileBackupPlanRequest", "ProfileBackupPlan", "CreateProfileBackup", "ProfileBackupOperation",
        "ProfileBackupManifest", "ProfileRestoreReport", "ProfileBackupError",
    }
    documents = read_json(contracts / "documents.schema.json")
    registry = Registry().with_resources([(documents["$id"], Resource.from_contents(documents))])
    schema = read_json(contracts / "profile-backup.schema.json")
    examples = read_json(contracts / "profile-backup.examples.json")
    counts = verify_examples(
        "profile backup", schema, examples, profile_backup_semantic_error, required, registry
    )
    print(f"Profile backup contract: {counts[True]} valid and {counts[False]} rejected examples")


if __name__ == "__main__":
    main()
