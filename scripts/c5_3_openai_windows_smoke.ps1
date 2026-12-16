#requires -Version 5.1
<#
.SYNOPSIS
  Opt-in C5.3 OpenAI Windows smoke harness (synthetic inputs only).

.DESCRIPTION
  Prepare: disposable profile root + library provision (budget, connection, profile shell).
  OfflineValidate: runs the offline Rust harness test (TLS replay, zero live calls).
  Live: production apollo.exe only, after explicit owner gate env and credential file.

  Credential never belongs in argv, chat, or the repo. Use a local file and -CredentialFile.
#>
[CmdletBinding()]
param(
    [ValidateSet('Prepare', 'OfflineValidate', 'Live')]
    [string] $Mode = 'Prepare',

    [string] $ProfileRoot,

    [string] $ApolloExe,

    [string] $CredentialFile,

    [string] $ScopeRoot,

    [int] $PeriodTokenCap = 500000,

    [int] $PeriodRequestCap = 2,

    [int] $MaxLiveRequests = 1
)

$ErrorActionPreference = 'Stop'
$ScriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir '..')).Path
if (-not $ApolloExe) {
    $ApolloExe = Join-Path $RepoRoot 'artifacts\apollo-v1.0.0\apollo.exe'
}
if (-not $ScopeRoot) {
    $ScopeRoot = Join-Path $RepoRoot 'tests\fixtures\c5_3_smoke\scope'
}

$Project = 'release-docs'
$SrcV1 = 'src_v1'
$SrcV2 = 'src_v2'
$Profile = 'openai'
$Destination = 'openai.api.responses'
$Model = 'gpt-5.4-mini-2026-03-17'
$LiveGateEnv = 'APOLLO_C53_LIVE_APPROVED'
$ReplayAddrEnv = 'APOLLO_OPENAI_QUALIFICATION_REPLAY_ADDR'
$ReplayCaEnv = 'APOLLO_OPENAI_QUALIFICATION_REPLAY_CA'

function Assert-DisposableProfileRoot {
    param([string] $Root)
    if (Test-Path (Join-Path $Root 'state.sqlite')) {
        throw "ProfileRoot must be empty; found existing state under $Root"
    }
}

function Assert-SyntheticScopeRoot {
    param([string] $Candidate)
    $expected = (Resolve-Path (Join-Path $RepoRoot 'tests\fixtures\c5_3_smoke\scope')).Path
    $actual = (Resolve-Path $Candidate).Path
    if ($actual -ne $expected) {
        throw "ScopeRoot must be the repo synthetic fixture: $expected"
    }
}

function Resolve-ProfileRoot {
    if ($ProfileRoot) {
        $resolved = (Resolve-Path $ProfileRoot).Path
        Assert-DisposableProfileRoot $resolved
        return $resolved
    }
    return (Join-Path ([System.IO.Path]::GetTempPath()) ("apollo-c53-smoke-" + [guid]::NewGuid().ToString('n')))
}

function Assert-NoReplayEnv {
    foreach ($name in @($ReplayAddrEnv, $ReplayCaEnv)) {
        if ([string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($name))) { continue }
        throw "$name is set; live smoke requires production transport without replay overrides"
    }
}

function Invoke-SetupProvision {
    param([string] $Root, [string] $CredPath, [string] $FixtureScope)
    $setup = Join-Path $RepoRoot 'target\debug\c53-smoke-setup.exe'
    if (-not (Test-Path $setup)) {
        Push-Location $RepoRoot
        $env:CARGO_INCREMENTAL = '0'
        cargo build -p c53-smoke-setup --locked | Out-Null
        Pop-Location
    }
    $args = @(
        'provision',
        '--data-dir', $Root,
        '--max-concurrency', '1',
        '--period-token-cap', "$PeriodTokenCap",
        '--period-request-cap', "$PeriodRequestCap"
    )
    if ($CredPath) { $args += @('--credential-file', $CredPath) }
    if ($FixtureScope) { $args += @('--fixture-scope', $FixtureScope) }
    & $setup @args
    if ($LASTEXITCODE -ne 0) { throw "c53-smoke-setup failed with exit $LASTEXITCODE" }
}

function Invoke-Apollo {
    param([string] $Root, [string] $Exe, [string[]] $Args)
    $out = & $Exe '--data-dir' $Root @Args 2>&1
    $code = $LASTEXITCODE
    $text = ($out | Out-String)
    return @{ Code = $code; Text = $text; Json = ($text.Split("`n")[0] | ConvertFrom-Json -ErrorAction SilentlyContinue) }
}

switch ($Mode) {
    'Prepare' {
        $root = Resolve-ProfileRoot
        New-Item -ItemType Directory -Force -Path $root | Out-Null
        Invoke-SetupProvision -Root $root -CredPath $CredentialFile
        Write-Host "Profile root: $root"
        Write-Host "Scope (synthetic): $ScopeRoot"
        Write-Host "Next: register project/sources and approve destination via apollo CLI, then serve and submit."
        Write-Host "Offline gate: .\scripts\c5_3_openai_windows_smoke.ps1 -Mode OfflineValidate"
        Write-Host "Live gate: set $LiveGateEnv=1 after Section 7 approval, then -Mode Live -CredentialFile <path>"
    }
    'OfflineValidate' {
        Push-Location $RepoRoot
        $env:CARGO_INCREMENTAL = '0'
        cargo test --locked -p apollo-cli --test c5_3_smoke_harness_offline -- --test-threads=1
        $code = $LASTEXITCODE
        Pop-Location
        if ($code -ne 0) { exit $code }
        Write-Host 'OfflineValidate: harness replay test passed (no live OpenAI calls).'
    }
    'Live' {
        Assert-NoReplayEnv
        if ([Environment]::GetEnvironmentVariable($LiveGateEnv) -ne '1') {
            throw "Live smoke blocked: set $LiveGateEnv=1 after owner approves destination, model, bounds and synthetic scope"
        }
        if (-not $CredentialFile -or -not (Test-Path $CredentialFile)) {
            throw 'Live smoke requires -CredentialFile pointing to a local secret file'
        }
        if ($MaxLiveRequests -lt 1) { throw 'MaxLiveRequests must be >= 1' }
        if (-not (Test-Path $ApolloExe)) {
            throw "Release executable missing: $ApolloExe (build or refresh artifacts/apollo-v1.0.0/)"
        }
        $root = Resolve-ProfileRoot
        New-Item -ItemType Directory -Force -Path $root | Out-Null
        $logs = Join-Path $root 'smoke-logs'
        New-Item -ItemType Directory -Force -Path $logs | Out-Null

        Assert-SyntheticScopeRoot $ScopeRoot
        $scopeAbs = Join-Path $root 'synthetic-scope'
        New-Item -ItemType Directory -Force -Path $scopeAbs | Out-Null
        foreach ($name in @('v1.md', 'v2.md')) {
            Copy-Item (Join-Path (Resolve-Path $ScopeRoot) $name) (Join-Path $scopeAbs $name) -Force
        }
        Invoke-SetupProvision -Root $root -CredPath $CredentialFile -FixtureScope $scopeAbs

        $endpoint = Join-Path $root 'runtime\endpoint.json'
        if (Test-Path $endpoint) { Remove-Item $endpoint -Force }
        $serve = Start-Process -FilePath $ApolloExe -ArgumentList @('serve', '--data-dir', $root) `
            -RedirectStandardOutput (Join-Path $logs 'serve.out') `
            -RedirectStandardError (Join-Path $logs 'serve.err') `
            -PassThru -WindowStyle Hidden
        try {
            $deadline = (Get-Date).AddSeconds(45)
            while (-not (Test-Path $endpoint)) {
                if ((Get-Date) -gt $deadline) { throw 'serve did not publish discovery' }
                Start-Sleep -Milliseconds 100
            }
            while ((Invoke-Apollo $root $ApolloExe @('status')).Code -ne 0) {
                if ((Get-Date) -gt $deadline) { throw 'service not ready' }
                Start-Sleep -Milliseconds 200
            }

            $put = Invoke-Apollo $root $ApolloExe @(
                'execution', 'profile', 'put', $Profile,
                '--adapter', 'cloud:openai',
                '--connection', 'openai-main',
                '--model', $Model,
                '--timeout-ms', '120000'
            )
            if ($put.Code -ne 0) { throw "profile put failed: $($put.Text)" }

            $dest = Invoke-Apollo $root $ApolloExe @(
                'execution', 'destination', 'set',
                '--project', $Project,
                '--destination', $Destination,
                '--approve',
                '--note', 'C5.3 synthetic smoke; store false; OpenAI API data controls apply'
            )
            if ($dest.Code -ne 0) { throw "destination approve failed: $($dest.Text)" }

            $probe = Invoke-Apollo $root $ApolloExe @('execution', 'probe', $Profile)
            if ($probe.Code -ne 0) { throw "probe failed: $($probe.Text)" }

            $adm = Invoke-Apollo $root $ApolloExe @(
                'submit',
                '--project', $Project,
                '--goal', 'Compare release notes',
                '--source', $SrcV1,
                '--source', $SrcV2,
                '--key', 'c53.live.ok',
                '--profile', $Profile
            )
            if ($adm.Code -ne 0) { throw "submit failed: $($adm.Text)" }
            $runId = $adm.Json.data.run_id
            if (-not $runId) { throw 'submit returned no run_id' }

            $wait = Invoke-Apollo $root $ApolloExe @('wait', $runId)
            if ($wait.Code -ne 0) { throw "wait failed (exit $($wait.Code)): $($wait.Text)" }

            $show = Invoke-Apollo $root $ApolloExe @('show', $runId)
            if ($show.Code -ne 0) { throw "show failed: $($show.Text)" }

            $evidencePath = Join-Path $RepoRoot 'state\reports\c53-live-evidence.json'
            $evidence = @{
                candidate_sha = (git -C $RepoRoot rev-parse HEAD 2>$null)
                apollo_exe = (Resolve-Path $ApolloExe).Path
                profile_root = $root
                destination = $Destination
                model_requested = $Model
                project_id = $Project
                source_ids = @($SrcV1, $SrcV2)
                run_id = $runId
                wait_exit = $wait.Code
                show = $show.Json.data
                data_controls_note = 'synthetic_markdown_only; store:false per adapter'
                live_requests_used = 1
                live_stop_pending = ($MaxLiveRequests -lt 2)
                offline_stop_evidence = 'c5_3a replay: c53a_stop_in_flight_closes_socket_and_publishes_nothing'
            }
            $evidence | ConvertTo-Json -Depth 12 | Set-Content -Encoding utf8 $evidencePath
            Write-Host "Live smoke attempt recorded under $evidencePath (gitignored)."
            Write-Host "Restart reopen and provider fields: complete in cursor.md from show JSON (redact secrets)."
        }
        finally {
            if ($serve -and -not $serve.HasExited) {
                Stop-Process -Id $serve.Id -Force -ErrorAction SilentlyContinue
            }
        }
    }
}