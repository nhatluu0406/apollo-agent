#requires -Version 5.1
<#
.SYNOPSIS
  Opt-in OpenAI Windows smoke harness (synthetic inputs only).

.DESCRIPTION
  OfflineValidate: Rust harness tests plus optional OfflineOrchestrate (test-only replay).
  Live: release apollo.exe built from the checkout (no portable preview default), owner gate, credential file.

  Credential never belongs in argv, chat, or the repo. Use a local file and -CredentialFile.
#>
[CmdletBinding()]
param(
    [ValidateSet('OfflineValidate', 'OfflineOrchestrate', 'Live')]
    [string] $Mode = 'OfflineValidate',

    [string] $ProfileRoot,

    [string] $ApolloExe,

    [string] $CredentialFile,

    [string] $ScopeRoot,

    [int] $PeriodTokenCap = 500000,

    [int] $PeriodRequestCap = 1,

    [switch] $SkipOfflineOrchestrate
)

$ErrorActionPreference = 'Stop'
$ScriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir '..')).Path
if (-not $ScopeRoot) {
    $ScopeRoot = Join-Path $RepoRoot 'tests\fixtures\openai-smoke'
}

$Project = 'release-docs'
$SrcV1 = 'src_v1'
$SrcV2 = 'src_v2'
$Profile = 'openai'
$Destination = 'openai.api.responses'
$Model = 'gpt-5.4-mini-2026-03-17'
$LiveGateEnv = 'APOLLO_OPENAI_SMOKE_LIVE_APPROVED'
$OfflineOrchestrateEnv = 'APOLLO_OPENAI_SMOKE_OFFLINE_ORCHESTRATE'
$ReplayAddrEnv = 'APOLLO_OPENAI_QUALIFICATION_REPLAY_ADDR'
$ReplayCaEnv = 'APOLLO_OPENAI_QUALIFICATION_REPLAY_CA'

function Assert-DisposableProfileRoot {
    param([string] $Root)
    foreach ($rel in @('state.sqlite', 'profile.json', 'runtime\endpoint.json')) {
        $candidate = Join-Path $Root $rel
        if (Test-Path $candidate) {
            throw "ProfileRoot must be fresh; found $rel under $Root"
        }
    }
    $credDir = Join-Path $Root 'credentials'
    if (Test-Path $credDir) {
        $entries = @(Get-ChildItem -Path $credDir -ErrorAction SilentlyContinue)
        if ($entries.Count -gt 0) {
            throw "ProfileRoot must be fresh; credentials/ is not empty under $Root"
        }
    }
}

function Assert-SyntheticScopeRoot {
    param([string] $Candidate)
    $expected = (Resolve-Path (Join-Path $RepoRoot 'tests\fixtures\openai-smoke')).Path
    $actual = (Resolve-Path $Candidate).Path
    if ($actual -ne $expected) {
        throw "ScopeRoot must be the repo synthetic fixture: $expected"
    }
}

function Resolve-ProfileRoot {
    param([switch] $AllowSpacesSegment)
    if ($ProfileRoot) {
        $resolved = (Resolve-Path $ProfileRoot).Path
        Assert-DisposableProfileRoot $resolved
        return $resolved
    }
    $parent = Join-Path ([System.IO.Path]::GetTempPath()) 'apollo-openai-smoke'
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $leaf = if ($AllowSpacesSegment) {
        'disposable profile ' + [guid]::NewGuid().ToString('n')
    } else {
        [guid]::NewGuid().ToString('n')
    }
    return (Join-Path $parent $leaf)
}

function Assert-NoReplayEnv {
    foreach ($name in @($ReplayAddrEnv, $ReplayCaEnv)) {
        if ([string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($name))) { continue }
        throw "$name is set; live smoke requires production transport without replay overrides"
    }
}

function Assert-CleanGitTree {
    $dirty = git -C $RepoRoot status --porcelain
    if ($dirty) {
        throw 'Live/release smoke requires a clean git working tree; commit or stash changes first'
    }
}

function Build-ReleaseApolloExe {
    Assert-CleanGitTree
    $exe = Join-Path $RepoRoot 'target\release\apollo.exe'
    Push-Location $RepoRoot
  $env:CARGO_INCREMENTAL = '0'
    cargo build --release -p apollo-cli --locked | Out-Null
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw 'release apollo-cli build failed' }
    Pop-Location
    if (-not (Test-Path $exe)) { throw "Release executable missing after build: $exe" }
    $sourceSha = (git -C $RepoRoot rev-parse HEAD)
    $hash = (Get-FileHash -Path $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    return @{ Path = $exe; SourceSha = $sourceSha; Sha256 = $hash }
}

function Resolve-LiveApolloExe {
    if ($ApolloExe) {
        if (-not (Test-Path $ApolloExe)) { throw "ApolloExe not found: $ApolloExe" }
        $resolved = (Resolve-Path $ApolloExe).Path
        $preview = Join-Path $RepoRoot 'artifacts\apollo-v1.0.0\apollo.exe'
        if ((Test-Path $preview) -and ((Resolve-Path $preview).Path -eq $resolved)) {
            throw 'Portable preview apollo.exe is not valid for live smoke; build target\release\apollo.exe from this checkout'
        }
        $sourceSha = (git -C $RepoRoot rev-parse HEAD)
        $hash = (Get-FileHash -Path $resolved -Algorithm SHA256).Hash.ToLowerInvariant()
        return @{ Path = $resolved; SourceSha = $sourceSha; Sha256 = $hash }
    }
    return Build-ReleaseApolloExe
}

function Build-OfflineReplayApolloExe {
    $exe = Join-Path $RepoRoot 'target\debug\apollo.exe'
    Push-Location $RepoRoot
    $env:CARGO_INCREMENTAL = '0'
    cargo build -p apollo-cli --features qualification-fixture --locked | Out-Null
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw 'debug apollo-cli (qualification-fixture) build failed' }
    Pop-Location
    if (-not (Test-Path $exe)) { throw "Debug executable missing: $exe" }
    return $exe
}

function Invoke-SetupProvision {
    param([string] $Root, [string] $CredPath, [string] $FixtureScope)
    Push-Location $RepoRoot
    $env:CARGO_INCREMENTAL = '0'
    cargo build -p openai-smoke-setup --locked | Out-Null
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw 'openai-smoke-setup build failed' }
    Pop-Location
    $setup = Join-Path $RepoRoot 'target\debug\openai-smoke-setup.exe'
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
    if ($LASTEXITCODE -ne 0) { throw "openai-smoke-setup failed with exit $LASTEXITCODE" }
}

function Invoke-Apollo {
    param([string] $Root, [string] $Exe, [string[]] $CommandArgs, [hashtable] $ExtraEnv)
    $saved = @{}
    if ($ExtraEnv) {
        foreach ($key in $ExtraEnv.Keys) {
            $saved[$key] = [Environment]::GetEnvironmentVariable($key)
            [Environment]::SetEnvironmentVariable($key, $ExtraEnv[$key])
        }
    }
    try {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $out = & $Exe '--data-dir' $Root @CommandArgs 2>&1
        $ErrorActionPreference = $prevEap
        $code = $LASTEXITCODE
        $text = ($out | Out-String)
        $line = ($text -split "`n")[0]
        $json = $null
        if ($line) {
            try {
                $json = $line | ConvertFrom-Json
            } catch {
                $json = $null
            }
        }
        return @{ Code = $code; Text = $text; Json = $json }
    }
    finally {
        foreach ($key in $saved.Keys) {
            [Environment]::SetEnvironmentVariable($key, $saved[$key])
        }
    }
}


function Start-ReplayServe {
    param([string] $Apollo, [string] $Root, [string] $LogPrefix, [string] $Logs)
    return Start-Process -FilePath $Apollo -WorkingDirectory $RepoRoot -ArgumentList @('serve', ('--data-dir="' + $Root + '"')) `
        -RedirectStandardOutput (Join-Path $Logs ($LogPrefix + '.out')) `
        -RedirectStandardError (Join-Path $Logs ($LogPrefix + '.err')) `
        -PassThru -WindowStyle Hidden
}


function Write-SmokeEvidence {
    param([string] $Path, [hashtable] $Body)
    $dir = Split-Path -Parent $Path
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    $Body | ConvertTo-Json -Depth 16 | Set-Content -Encoding utf8 $Path
}

function New-ApprovalProposal {
    return @{
        max_live_requests = 1
        period_token_cap = $PeriodTokenCap
        period_request_cap = $PeriodRequestCap
        destination = $Destination
        model = $Model
        synthetic_scope_fixture = (Resolve-Path $ScopeRoot).Path
        note = 'Owner Section 7 approval required before setting APOLLO_OPENAI_SMOKE_LIVE_APPROVED=1'
    }
}

function Invoke-OfflineOrchestrate {
    if ([Environment]::GetEnvironmentVariable($OfflineOrchestrateEnv) -ne '1') {
        throw "OfflineOrchestrate blocked: set ${OfflineOrchestrateEnv}=1 for test-only replay orchestration"
    }
    $apollo = Build-OfflineReplayApolloExe
    $replayBin = Join-Path $RepoRoot 'target\debug\openai-smoke-replay.exe'
    Push-Location $RepoRoot
    cargo build -p openai-smoke-setup --bin openai-smoke-replay --locked | Out-Null
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw 'openai-smoke-replay build failed' }
    Pop-Location
    $replayBin = Join-Path $RepoRoot 'target\debug\openai-smoke-replay.exe'
    $work = Join-Path $env:TEMP ('openai-smoke-work-' + [guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $root = Resolve-ProfileRoot -AllowSpacesSegment
    $logs = Join-Path $work 'logs'
    New-Item -ItemType Directory -Force -Path $logs | Out-Null
    $replayDir = Join-Path $work 'replay-state'
    New-Item -ItemType Directory -Force -Path $replayDir | Out-Null

    $keyFile = Join-Path $work 'synthetic-key.txt'
    [System.IO.File]::WriteAllText(
        $keyFile,
        'sk-apollo-c53a-SYNTHETIC-KEY-0123456789abcdef',
        [System.Text.UTF8Encoding]::new($false)
    )

    Assert-SyntheticScopeRoot $ScopeRoot
    $scopeAbs = Join-Path $work 'synthetic-scope'
    New-Item -ItemType Directory -Force -Path $scopeAbs | Out-Null
    foreach ($name in @('v1.md', 'v2.md')) {
        Copy-Item (Join-Path (Resolve-Path $ScopeRoot) $name) (Join-Path $scopeAbs $name) -Force
    }
    Invoke-SetupProvision -Root $root -CredPath $keyFile -FixtureScope $scopeAbs

    $replayProc = Start-Process -FilePath $replayBin -ArgumentList @($replayDir) `
        -RedirectStandardOutput (Join-Path $logs 'replay.out') `
        -RedirectStandardError (Join-Path $logs 'replay.err') `
        -PassThru -WindowStyle Hidden
    try {
        $deadline = (Get-Date).AddSeconds(30)
        while (-not (Test-Path (Join-Path $replayDir 'replay.addr'))) {
            if ((Get-Date) -gt $deadline) { throw 'replay sidecar did not publish address' }
            Start-Sleep -Milliseconds 100
        }
        $replayAddr = (Get-Content (Join-Path $replayDir 'replay.addr') -Raw).Trim()
        $replayCa = (Resolve-Path (Join-Path $replayDir 'replay-ca.pem')).Path
        $replayEnv = @{
            $ReplayAddrEnv = $replayAddr
            $ReplayCaEnv    = $replayCa
        }

        foreach ($key in $replayEnv.Keys) {
            [Environment]::SetEnvironmentVariable($key, $replayEnv[$key])
        }

        $endpoint = Join-Path $root 'runtime\endpoint.json'
        if (Test-Path $endpoint) { Remove-Item $endpoint -Force }
        $serve = Start-ReplayServe -Apollo $apollo -Root $root -LogPrefix 'serve' -Logs $logs
        $readyDeadline = (Get-Date).AddSeconds(45)
        while (-not (Test-Path $endpoint)) {
            if ((Get-Date) -gt $readyDeadline) { throw 'serve did not publish discovery' }
            Start-Sleep -Milliseconds 100
        }
        $readyDeadline = (Get-Date).AddSeconds(45)
        while ((Invoke-Apollo $root $apollo @('status') $replayEnv).Code -ne 0) {
            if ((Get-Date) -gt $readyDeadline) { throw 'service not ready under replay' }
            Start-Sleep -Milliseconds 200
        }

        $put = Invoke-Apollo $root $apollo @(
            'execution', 'profile', 'put', $Profile,
            '--adapter', 'cloud:openai',
            '--connection', 'openai-main',
            '--model', $Model,
            '--timeout-ms', '120000'
        ) $replayEnv
        if ($put.Code -ne 0) { throw "profile put failed: $($put.Text)" }

        $dest = Invoke-Apollo $root $apollo @(
            'execution', 'destination', 'set',
            '--project', $Project,
            '--destination', $Destination,
            '--approve',
            '--note', 'offline orchestration synthetic replay only'
        ) $replayEnv
        if ($dest.Code -ne 0) { throw "destination approve failed: $($dest.Text)" }

        if ((Invoke-Apollo $root $apollo @('execution', 'probe', $Profile) $replayEnv).Code -ne 0) {
            throw 'probe failed'
        }

        $adm = Invoke-Apollo $root $apollo @(
            'submit',
            '--project', $Project,
            '--goal', 'Compare release notes',
            '--source', $SrcV1,
            '--source', $SrcV2,
            '--key', 'openai.smoke.offline.ok',
            '--profile', $Profile
        ) $replayEnv
        if ($adm.Code -ne 0) { throw "submit failed: $($adm.Text)" }
        $runId = $adm.Json.data.run_id
        if (-not $runId) { throw 'submit returned no run_id' }

        $wait = Invoke-Apollo $root $apollo @('wait', $runId) $replayEnv
        if ($wait.Code -ne 0) { throw "wait failed: $($wait.Text)" }
        $reportRef = $wait.Json.data.outcome.report.ref_id
        $reportSha = $wait.Json.data.outcome.report.sha256

        $show = Invoke-Apollo $root $apollo @('show', $runId) $replayEnv
        if ($show.Code -ne 0) { throw "show failed: $($show.Text)" }
        $executionBefore = $show.Json.data.execution

        if ($serve -and -not $serve.HasExited) { Stop-Process -Id $serve.Id -Force -ErrorAction SilentlyContinue }
        $serve = Start-ReplayServe -Apollo $apollo -Root $root -LogPrefix 'serve2' -Logs $logs
        $readyDeadline = (Get-Date).AddSeconds(45)
        while ((Invoke-Apollo $root $apollo @('status') $replayEnv).Code -ne 0) {
            if ((Get-Date) -gt $readyDeadline) { throw 'service not ready after restart' }
            Start-Sleep -Milliseconds 200
        }

        $show2 = Invoke-Apollo $root $apollo @('show', $runId) $replayEnv
        if ($show2.Code -ne 0) { throw "show after restart failed: $($show2.Text)" }
        if (($show2.Json.data.execution | ConvertTo-Json -Depth 12) -ne ($executionBefore | ConvertTo-Json -Depth 12)) {
            throw 'execution snapshot changed after restart'
        }
        $reopenedRef = $show2.Json.data.outcome.report.ref_id
        $reopenedSha = $show2.Json.data.outcome.report.sha256
        if ($reopenedRef -ne $reportRef -or $reopenedSha -ne $reportSha) {
            throw 'report receipt mismatch after restart'
        }

        $artifact = Invoke-Apollo $root $apollo @('artifact', $runId, $reportRef) $replayEnv
        if ($artifact.Code -ne 0) { throw "artifact failed: $($artifact.Text)" }
        $artifactJson = ($artifact.Text -split "`n")[0] | ConvertFrom-Json
        $artifactBytes = [System.Convert]::FromBase64String($artifactJson.data.bytes)
        $artifactBody = [System.Text.Encoding]::UTF8.GetString($artifactBytes)
        if ($artifactJson.data.sha256 -ne $reportSha) {
            throw 'artifact sha256 mismatch after restart'
        }
        if (-not ($artifactBody -match 'Status: Draft' -and $artifactBody -match 'Gate: Offline')) {
            throw 'artifact body missing synthetic comparison markers'
        }

        $exeInfo = @{
            path = $apollo
            build_profile = 'debug+qualification-fixture'
            source_sha = (git -C $RepoRoot rev-parse HEAD)
            sha256 = (Get-FileHash -Path $apollo -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        $evidencePath = Join-Path $RepoRoot 'state\reports\openai-smoke-offline-evidence.json'
        Write-SmokeEvidence -Path $evidencePath -Body @{
            mode = 'OfflineOrchestrate'
            candidate_sha = (git -C $RepoRoot rev-parse HEAD)
            apollo_exe = $exeInfo
            profile_root = $root
            profile_root_has_spaces = ($root -match ' ')
            replay = @{ addr = $replayAddr; ca_pem = $replayCa }
            run_id = $runId
            report = @{ ref_id = $reportRef; sha256 = $reportSha }
            execution_snapshot = $executionBefore
            reopen_checks = @{
                show_execution_unchanged = $true
                report_ref_unchanged = $true
                artifact_contains_synthetic_markers = $true
            }
            live_stop_pending = $true
            offline_stop_evidence = 'c5_3a replay: c53a_stop_in_flight_closes_socket_and_publishes_nothing'
            approval_proposal = (New-ApprovalProposal)
            data_controls_note = 'synthetic_markdown_only; store:false per adapter'
        }
        Write-Host "Offline orchestration evidence: $evidencePath"
    }
    finally {
        if ($serve -and -not $serve.HasExited) {
            Stop-Process -Id $serve.Id -Force -ErrorAction SilentlyContinue
        }
        foreach ($key in $replayEnv.Keys) {
            [Environment]::SetEnvironmentVariable($key, $null)
        }
        if ($replayProc -and -not $replayProc.HasExited) {
            Stop-Process -Id $replayProc.Id -Force -ErrorAction SilentlyContinue
        }
    }
}

switch ($Mode) {
    'OfflineValidate' {
        Push-Location $RepoRoot
        $env:CARGO_INCREMENTAL = '0'
        cargo test --locked -p apollo-cli --test openai_smoke_harness_offline -- --test-threads=1
        if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
        cargo test --locked -p openai-smoke-setup -- --test-threads=1
        $code = $LASTEXITCODE
        Pop-Location
        if ($code -ne 0) { exit $code }
        if (-not $SkipOfflineOrchestrate) {
            $prior = [Environment]::GetEnvironmentVariable($OfflineOrchestrateEnv)
            [Environment]::SetEnvironmentVariable($OfflineOrchestrateEnv, '1')
            try {
                Invoke-OfflineOrchestrate
            }
            finally {
                [Environment]::SetEnvironmentVariable($OfflineOrchestrateEnv, $prior)
            }
        }
        Write-Host 'OfflineValidate: harness tests and orchestration passed (no live OpenAI calls).'
    }
    'OfflineOrchestrate' {
        Invoke-OfflineOrchestrate
    }
    'Live' {
        Assert-NoReplayEnv
        if ([Environment]::GetEnvironmentVariable($LiveGateEnv) -ne '1') {
            throw "Live smoke blocked: set $LiveGateEnv=1 after owner approves destination, model, bounds and synthetic scope"
        }
        if (-not $CredentialFile -or -not (Test-Path $CredentialFile)) {
            throw 'Live smoke requires -CredentialFile pointing to a local secret file'
        }
        $exeInfo = Resolve-LiveApolloExe
        $apolloResolved = $exeInfo.Path

        $work = Join-Path $env:TEMP ('openai-smoke-live-' + [guid]::NewGuid().ToString('n'))
        New-Item -ItemType Directory -Force -Path $work | Out-Null
        $root = Resolve-ProfileRoot
        $logs = Join-Path $work 'logs'
        New-Item -ItemType Directory -Force -Path $logs | Out-Null

        Assert-SyntheticScopeRoot $ScopeRoot
        $scopeAbs = Join-Path $work 'synthetic-scope'
        New-Item -ItemType Directory -Force -Path $scopeAbs | Out-Null
        foreach ($name in @('v1.md', 'v2.md')) {
            Copy-Item (Join-Path (Resolve-Path $ScopeRoot) $name) (Join-Path $scopeAbs $name) -Force
        }
        Invoke-SetupProvision -Root $root -CredPath $CredentialFile -FixtureScope $scopeAbs

        $endpoint = Join-Path $root 'runtime\endpoint.json'
        if (Test-Path $endpoint) { Remove-Item $endpoint -Force }
        $serve = Start-Process -FilePath $apolloResolved -WorkingDirectory $RepoRoot -ArgumentList @('serve', ('--data-dir="' + $root + '"')) `
            -RedirectStandardOutput (Join-Path $logs 'serve.out') `
            -RedirectStandardError (Join-Path $logs 'serve.err') `
            -PassThru -WindowStyle Hidden
        try {
            $deadline = (Get-Date).AddSeconds(45)
            while (-not (Test-Path $endpoint)) {
                if ((Get-Date) -gt $deadline) { throw 'serve did not publish discovery' }
                Start-Sleep -Milliseconds 100
            }
            while ((Invoke-Apollo $root $apolloResolved @('status')).Code -ne 0) {
                if ((Get-Date) -gt $deadline) { throw 'service not ready' }
                Start-Sleep -Milliseconds 200
            }

            $put = Invoke-Apollo $root $apolloResolved @(
                'execution', 'profile', 'put', $Profile,
                '--adapter', 'cloud:openai',
                '--connection', 'openai-main',
                '--model', $Model,
                '--timeout-ms', '120000'
            )
            if ($put.Code -ne 0) { throw "profile put failed: $($put.Text)" }

            $dest = Invoke-Apollo $root $apolloResolved @(
                'execution', 'destination', 'set',
                '--project', $Project,
                '--destination', $Destination,
                '--approve',
                '--note', 'OpenAI synthetic smoke; store false; OpenAI API data controls apply'
            )
            if ($dest.Code -ne 0) { throw "destination approve failed: $($dest.Text)" }

            $probe = Invoke-Apollo $root $apolloResolved @('execution', 'probe', $Profile)
            if ($probe.Code -ne 0) { throw "probe failed: $($probe.Text)" }

            $adm = Invoke-Apollo $root $apolloResolved @(
                'submit',
                '--project', $Project,
                '--goal', 'Compare release notes',
                '--source', $SrcV1,
                '--source', $SrcV2,
                '--key', 'openai.smoke.live.ok',
                '--profile', $Profile
            )
            if ($adm.Code -ne 0) { throw "submit failed: $($adm.Text)" }
            $runId = $adm.Json.data.run_id
            if (-not $runId) { throw 'submit returned no run_id' }

            $wait = Invoke-Apollo $root $apolloResolved @('wait', $runId)
            if ($wait.Code -ne 0) {
                $redacted = @{
                    mode = 'Live'
                    failed = $true
                    run_id = $runId
                    wait_exit = $wait.Code
                    wait_text_redacted = ($wait.Text -replace 'sk-[A-Za-z0-9_-]+', '[REDACTED]')
                    live_stop_pending = $true
                }
                Write-SmokeEvidence -Path (Join-Path $RepoRoot 'state\reports\openai-smoke-live-evidence.json') -Body $redacted
                throw "wait failed (exit $($wait.Code)); redacted evidence written"
            }
            $reportRef = $wait.Json.data.outcome.report.ref_id
            $reportSha = $wait.Json.data.outcome.report.sha256

            $show = Invoke-Apollo $root $apolloResolved @('show', $runId)
            if ($show.Code -ne 0) { throw "show failed: $($show.Text)" }
            $executionBefore = $show.Json.data.execution

            if ($serve -and -not $serve.HasExited) { Stop-Process -Id $serve.Id -Force -ErrorAction SilentlyContinue }
        $serve = Start-Process -FilePath $apolloResolved -WorkingDirectory $RepoRoot -ArgumentList @('serve', ('--data-dir="' + $root + '"')) `
                -RedirectStandardOutput (Join-Path $logs 'serve2.out') `
                -RedirectStandardError (Join-Path $logs 'serve2.err') `
                -PassThru -WindowStyle Hidden
            $deadline = (Get-Date).AddSeconds(45)
            while ((Invoke-Apollo $root $apolloResolved @('status')).Code -ne 0) {
                if ((Get-Date) -gt $deadline) { throw 'service not ready after restart' }
                Start-Sleep -Milliseconds 200
            }

            $show2 = Invoke-Apollo $root $apolloResolved @('show', $runId)
            if ($show2.Code -ne 0) { throw "show after restart failed: $($show2.Text)" }
            $artifact = Invoke-Apollo $root $apolloResolved @('artifact', $runId, $reportRef)
            if ($artifact.Code -ne 0) { throw "artifact after restart failed: $($artifact.Text)" }

            $evidencePath = Join-Path $RepoRoot 'state\reports\openai-smoke-live-evidence.json'
            Write-SmokeEvidence -Path $evidencePath -Body @{
                mode = 'Live'
                candidate_sha = (git -C $RepoRoot rev-parse HEAD)
                apollo_exe = $exeInfo
                profile_root = $root
                destination = $Destination
                model_requested = $Model
                project_id = $Project
                source_ids = @($SrcV1, $SrcV2)
                run_id = $runId
                wait_exit = $wait.Code
                report = @{ ref_id = $reportRef; sha256 = $reportSha }
                show_execution = $executionBefore
                reopen = @{
                    show = $show2.Json.data
                    artifact_exit = $artifact.Code
                }
                data_controls_note = 'synthetic_markdown_only; store:false per adapter'
                live_requests_used = 1
                live_stop_pending = $true
                offline_stop_evidence = 'c5_3a replay: c53a_stop_in_flight_closes_socket_and_publishes_nothing'
                approval_proposal = (New-ApprovalProposal)
            }
            Write-Host "Live smoke attempt recorded under $evidencePath (gitignored)."
        }
        finally {
            if ($serve -and -not $serve.HasExited) {
                Stop-Process -Id $serve.Id -Force -ErrorAction SilentlyContinue
            }
        }
    }
}
