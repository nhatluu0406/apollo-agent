"""Offline fixtures for the review verdict parser. No reviewer process is started.

Run: python -m unittest scripts/test_review_verdict.py
"""

import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PARSER = Path(__file__).resolve().parent / "review_verdict.ps1"
SHELL = shutil.which("powershell") or shutil.which("pwsh")
SHA = "a1b2" * 10
OTHER = "c76019f1795ee74f50a9fe5d8faacd2bff9b273f"
BODY = "## Commands\n\n1. `git rev-parse HEAD`: passed and matches the candidate."
GOOD = f"VERDICT: PASS\nSHA: {SHA}\n\n{BODY}"
PREAMBLE = "Waiting for the `profile_backup` build and test run to finish.\n"

RUN = """
param([string]$Parser, [string]$Cases, [string]$Sha)
$ErrorActionPreference = 'Stop'
. $Parser
$out = [ordered]@{}
foreach ($file in Get-ChildItem -LiteralPath $Cases -Filter *.jsonl) {
    $lines = @(Get-Content -LiteralPath $file.FullName -Encoding UTF8)
    $out[$file.BaseName] = Read-ReviewEvents -Lines $lines -Sha $Sha
}
ConvertTo-Json -InputObject $out -Depth 4 -Compress
"""


def result(response, status="SUCCESS"):
    return json.dumps({"event": "result", "result": {"status": status, "response": response}})


def stream(response, status="SUCCESS"):
    return json.dumps({"event": "progress"}) + "\n" + result(response, status) + "\n"


ACCEPTED = {
    "filename": (stream("Running scripts/test_review_verdict.py\n" + GOOD), "PASS"),
    "literal_markers": (stream(GOOD + "\n- `VERDICT:` is followed by a result\n- `SHA:` pins it."), "PASS"),
    "literal_table": (stream(GOOD + "\n| `VERDICT:` | first line |\n| `SHA:` | second line |"), "PASS"),
    "trailing_space": (stream(GOOD.replace("PASS\n", "PASS  \n").replace(SHA, SHA + "\t")), "PASS"),
    "plain": (stream(GOOD), "PASS"),
    "fail": (stream(GOOD.replace("PASS", "FAIL")), "FAIL"),
    "blocked": (stream(GOOD.replace("PASS", "BLOCKED")), "BLOCKED"),
    "crlf": (stream(GOOD.replace("\n", "\r\n")), "PASS"),
    "progress_preamble": (stream(PREAMBLE + GOOD), "PASS"),
    "inline_mention_in_body": (stream(GOOD + "\nThe parser reads the `VERDICT:` line."), "PASS"),
    "literal_markers_in_preamble": (stream("Running tests for `VERDICT:` and `SHA:` headers.\n" + GOOD), "PASS"),
    "digest_and_commit_in_body": (stream(GOOD + f"\nSHA-256: {'ab' * 32}\nCommit {OTHER} was read."), "PASS"),
}

REJECTED = {
    "no_verdict": stream(BODY),
    "numbered_failure": stream(GOOD + "\n1. VERDICT: FAIL"),
    "quoted_failure": stream(GOOD + '\n"VERDICT: FAIL"'),
    "quoted_backtick": stream(GOOD + "\n- `VERDICT: FAIL`"),
    "table_failure": stream(GOOD + "\n| VERDICT: FAIL | final |"),
    "bracketed_failure": stream(GOOD + "\n[VERDICT: FAIL]"),
    "table_sha": stream(GOOD + f"\n| SHA: {OTHER} |"),
    "second_cell_failure": stream(GOOD + "\n| Scope 2 | VERDICT: FAIL |"),
    "second_cell_sha": stream(GOOD + f"\n| Candidate | SHA: {OTHER} |"),
    "prefixed_failure": stream(GOOD + "\nFinal VERDICT: FAIL"),
    "prefixed_sha": stream(GOOD + f"\nCandidate SHA: {OTHER}"),
    "braced_failure": stream(GOOD + "\n{VERDICT: FAIL}"),
    "angled_failure": stream(GOOD + "\n<VERDICT: FAIL>"),
    "code_label_failure": stream(GOOD + "\n`VERDICT:` FAIL"),
    "code_label_cell_failure": stream(GOOD + "\n| `VERDICT:` | FAIL |"),
    "code_label_sha": stream(GOOD + f"\n`SHA:` {OTHER}"),
    "italic_failure": stream(GOOD + "\n_VERDICT: FAIL_"),
    "bold_failure": stream(GOOD + "\n__VERDICT: FAIL__"),
    "italic_label_failure": stream(GOOD + "\n_VERDICT_: FAIL"),
    "italic_result_failure": stream(GOOD + "\nVERDICT: _FAIL_"),
    "bold_label_sha": stream(GOOD + f"\n__SHA__: {OTHER}"),
    "italic_sha": stream(GOOD + f"\n_SHA: {OTHER}_"),
    "italic_verdict_in_preamble": stream("_The verdict: PASS_\n" + GOOD),
    "sha_suffix": stream(GOOD + f"\nSHA: {SHA}00"),
    "sha_conflict": stream(GOOD + f"\nSHA: {OTHER} and {SHA}"),
    "wrong_sha": stream(GOOD.replace(SHA, OTHER)),
    "short_sha": stream(GOOD.replace(SHA, SHA[:7])),
    "missing_sha": stream(f"VERDICT: PASS\n\n{BODY}"),
    "sha_not_adjacent": stream(f"VERDICT: PASS\n\nSHA: {SHA}\n\n{BODY}"),
    "another_sha_in_body": stream(GOOD + f"\nSHA: {OTHER}"),
    "stale_sha_in_preamble": stream(f"SHA: {OTHER}\n" + GOOD),
    "unknown_word": stream(GOOD.replace("PASS", "PASSED")),
    "placeholder": stream(GOOD.replace("PASS", "<PASS|FAIL|BLOCKED>")),
    "lowercase": stream(GOOD.replace("VERDICT: PASS", "verdict: pass")),
    "duplicate": stream(GOOD + "\n\n" + GOOD),
    "conflicting": stream(GOOD + "\n\n" + GOOD.replace("PASS", "FAIL")),
    "conflicting_bold": stream(GOOD + "\n\n**VERDICT: FAIL**"),
    "quoted": stream(f"> VERDICT: PASS\n> SHA: {SHA}\n\n{BODY}"),
    "fenced": stream(f"```\n{GOOD}\n```"),
    "verdict_in_preamble": stream("The verdict: PASS is likely.\n" + GOOD),
    "long_preamble": stream("Still working.\n" * 6 + GOOD),
    "empty_body": stream(f"VERDICT: PASS\nSHA: {SHA}\n"),
    "thin_body": stream(f"VERDICT: PASS\nSHA: {SHA}\n\nDone."),
    "not_success": stream(GOOD, "ERROR"),
    "null_response": stream(None),
    "empty_stream": "",
    "no_result": json.dumps({"event": "progress"}) + "\n",
    "two_results": result(GOOD) + "\n" + result(GOOD) + "\n",
    "events_after_result": result(GOOD) + "\n" + json.dumps({"event": "progress"}) + "\n",
    "cut_off": stream(GOOD)[:-40],
}


@unittest.skipUnless(SHELL, "PowerShell is not installed")
class ReviewVerdict(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cases = {name: text for name, (text, _) in ACCEPTED.items()} | REJECTED
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "run.ps1"
            script.write_text(RUN, encoding="utf-8")
            folder = Path(tmp) / "cases"
            folder.mkdir()
            for name, text in cases.items():
                (folder / f"{name}.jsonl").write_text(text, encoding="utf-8", newline="")
            command = [SHELL, "-NoProfile", "-NonInteractive"]
            if Path(SHELL).stem.lower() == "powershell":
                command += ["-ExecutionPolicy", "Bypass"]
            command += ["-File", str(script), "-Parser", str(PARSER)]
            command += ["-Cases", str(folder), "-Sha", SHA]
            done = subprocess.run(command, capture_output=True, text=True, timeout=120)
        if done.returncode != 0:
            raise AssertionError(done.stderr)
        cls.read = json.loads(done.stdout)

    def test_complete_verdicts_are_read(self):
        for name, (_, verdict) in ACCEPTED.items():
            with self.subTest(name):
                self.assertIsNone(self.read[name]["Blocker"])
                self.assertEqual(self.read[name]["Verdict"], verdict)
                self.assertTrue(self.read[name]["Report"].startswith(f"VERDICT: {verdict}\nSHA: {SHA}\n"))

    def test_anything_else_is_blocked(self):
        for name in REJECTED:
            with self.subTest(name):
                self.assertTrue(self.read[name]["Blocker"])
                self.assertEqual(self.read[name]["Verdict"], "BLOCKED")
                self.assertIsNone(self.read[name]["Report"])


if __name__ == "__main__":
    unittest.main()
