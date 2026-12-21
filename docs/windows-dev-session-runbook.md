# Windows development session runbook

Repeatable disposable sessions live under ignored [`state/dev/`](../STACK.md#windows-data-location). Each **new** session name gets one portable bundle:

```text
state/dev/<session>/
  apollo-runner.exe       copy of target/debug/apollo-runner.exe
  apollo.exe              copy of target/debug/apollo.exe
  data/                   profile root (sibling; created by runner or Desktop)
  inputs/                 synthetic fixtures
  captures/               local transcripts (never committed)
```

The packaged preview at `artifacts/apollo-v1.0.0/` and any other `state/dev/*` trees stay untouched. Use a **fresh session name** for each new bundle; completed sessions may be kept locally. There is no automated reset in O1.1.

## Build (repository Cargo defaults)

One job, no incremental compilation:

```powershell
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_INCREMENTAL = '0'
cargo build -p apollo-cli --locked
cargo build -p apollo-desktop --locked
```

To verify a **workspace relink** while a detached runner keeps the **staged** image, force CLI to rebuild without restaging:

```powershell
cargo clean -p apollo-cli
cargo build -p apollo-cli --locked   # must show Compiling apollo-cli, not only Finished
```

## Stage (new name only)

```powershell
.\scripts\dev_session.ps1 -Session <fresh-name>
```

The script refuses an existing session name, paths outside `state/dev/`, and reparse points among ancestors. It does not pre-create `data/` or apply recursive ACL changes to profile contents. On Windows it sets ACL once on the **new** session directory (non-recursive) so child folders inherit; failure aborts staging. Output is JSON with absolute `session`, `data`, `apollo`, and `desktop` paths.

## Launch, close and reopen from another cwd

Portable sibling `data/` follows the staged Desktop executable ([contract](../contracts/v1/runtime-bootstrap.md#data-root-selection)):

```powershell
$session = '<absolute>\state\dev\<session>'
$other = $env:TEMP
$desk = Start-Process -FilePath (Join-Path $session 'apollo.exe') -WorkingDirectory $other -PassThru
```

Confirm the profile with the staged CLI (explicit root until `data/` exists, then the same path):

```powershell
& (Join-Path $session 'apollo-runner.exe') --data-dir (Join-Path $session 'data') status
```

Record `profile_id`, `instance_id`, and discovery `pid`. While Desktop is open, `data/desktop.lock` should exist. Close the window (`CloseMainWindow()` or owner gesture), wait for the process to exit, then **reopen** the same staged `apollo.exe` from another cwd. CLI `status` on the same `--data-dir` must show the same `profile_id` and, while the runner still serves, the same `instance_id`.

Alternatively start a detached staged runner first:

```powershell
Start-Process (Join-Path $session 'apollo-runner.exe') -ArgumentList '--data-dir',(Join-Path $session 'data'),'serve' -WindowStyle Hidden
```

Confirm the running image path is the staged `apollo-runner.exe`, not `target/debug/apollo-runner.exe`.

## Stop (scoped authenticated shutdown)

Stop only the runner for **this** session root:

```powershell
& (Join-Path $session 'apollo-runner.exe') --data-dir (Join-Path $session 'data') shutdown
```

Exit code `0` is confirmed shutdown. Exit `3` (`shutdown_unconfirmed`) is ambiguous: do not treat the profile as idle. Closing the Desktop window does not stop the runner.

## Isolation and sentinel

A second session name stages a separate tree and profile. For reset-style checks without touching preview data, keep a marker only under a disposable fixture, e.g. `state/dev/o11-fixture-sentinel/do-not-delete.txt`, and verify dev staging does not modify it.

## Evidence

Record commands and output under `state/dev/<session>/captures/` and handoffs in `state/reports/cursor.md` and `state/reports/grok.md`.