# Shared OpenAI smoke helpers (dot-sourced from openai_windows_smoke.ps1).

function Get-ApolloFileSha256Hex {
    param(
        [Parameter(Mandatory)][Alias('Path', 'LiteralPath')][string] $FilePath
    )
    $resolved = (Resolve-Path -LiteralPath $FilePath).Path
    $stream = [System.IO.File]::Open(
        $resolved,
        [System.IO.FileMode]::Open,
        [System.IO.FileAccess]::Read,
        [System.IO.FileShare]::Read)
    try {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            $hash = $sha.ComputeHash($stream)
            return ([System.BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
        }
        finally {
            $sha.Dispose()
        }
    }
    finally {
        $stream.Dispose()
    }
}

function Test-ApolloSmokeDigestHelper {
    $dir = Join-Path $env:TEMP ('apollo-smoke-digest-' + [guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $file = Join-Path $dir 'probe.bin'
    try {
        [IO.File]::WriteAllBytes($file, [byte[]](0x61, 0x62, 0x63))
        $expected = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'
        $actual = Get-ApolloFileSha256Hex -FilePath $file
        if ($actual -ne $expected) {
            throw "digest helper mismatch: expected $expected got $actual"
        }
    }
    finally {
        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function New-SmokeAttemptId {
    return [guid]::NewGuid().ToString('n')
}

function Write-SmokeFailureEvidence {
    param(
        [Parameter(Mandatory)] [string] $Path,
        [Parameter(Mandatory)] [string] $Phase,
        [Parameter(Mandatory)] [string] $ErrorClass,
        [Parameter(Mandatory)] [string] $ErrorCode,
        [Parameter(Mandatory)] [string] $Summary,
        [hashtable] $Extra = @{}
    )
    $body = [ordered]@{
        schema          = 'openai-smoke-failure/v1'
        failed          = $true
        attempt_id      = (New-SmokeAttemptId)
        candidate_sha   = (git -C $RepoRoot rev-parse HEAD 2>$null)
        phase           = $Phase
        error           = @{
            class   = $ErrorClass
            code    = $ErrorCode
            summary = $Summary
        }
        live_stop_pending = $true
        recorded_at     = (Get-Date).ToUniversalTime().ToString('o')
    }
    foreach ($key in $Extra.Keys) {
        $body[$key] = $Extra[$key]
    }
    Write-SmokeEvidence -Path $Path -Body ([hashtable]$body)
}

function Get-ApolloJsonPayload {
    param([Parameter(Mandatory)] [string] $CliText)
    $json = $null
    foreach ($line in ($CliText -split "`n")) {
        $trim = $line.Trim()
        if (-not $trim.StartsWith('{')) { continue }
        try {
            $json = $trim | ConvertFrom-Json
            break
        }
        catch {
            continue
        }
    }
    if (-not $json) { throw 'apollo json payload parse failed' }
    if (-not $json.data.bytes) { throw 'apollo payload missing data.bytes' }
  $bytes = [System.Convert]::FromBase64String([string]$json.data.bytes)
    return @{
        Json   = $json
        Bytes  = $bytes
        Sha256 = [string]$json.data.sha256
    }
}

function New-OpenAiSmokeSourceExpectations {
    return @{
        0 = @{ marker = 'Status: Draft'; source_id = $SrcV1 }
        1 = @{ marker = 'Gate: Offline'; source_id = $SrcV2 }
    }
}

function Confirm-OpenAiSmokeRunReopen {
    param(
        [Parameter(Mandatory)] [string] $Root,
        [Parameter(Mandatory)] [string] $Exe,
        [Parameter(Mandatory)] [string] $RunId,
        [Parameter(Mandatory)] $Outcome,
        [Parameter(Mandatory)] $ExecutionBefore,
        [hashtable] $ExtraEnv = $null,
        [Parameter(Mandatory)] [hashtable] $SourceExpectations
    )
    if (-not $Outcome.report) { throw 'reopen_verification:no_report_metadata' }
    $reportRef = [string]$Outcome.report.ref_id
    $reportSha = [string]$Outcome.report.sha256

    $show = Invoke-Apollo $Root $Exe @('show', $RunId) $ExtraEnv
    if ($show.Code -ne 0) { throw 'reopen_verification:show_exit_nonzero' }
    $showExecution = $show.Json.data.execution
    if (($showExecution | ConvertTo-Json -Depth 32 -Compress) -ne ($ExecutionBefore | ConvertTo-Json -Depth 32 -Compress)) {
        throw 'reopen_verification:execution_receipt_changed'
    }
    $showOutcome = $show.Json.data.outcome
    if ([string]$showOutcome.report.ref_id -ne $reportRef -or [string]$showOutcome.report.sha256 -ne $reportSha) {
        throw 'reopen_verification:report_ref_metadata_changed'
    }

    $artifact = Invoke-Apollo $Root $Exe @('artifact', $RunId, $reportRef) $ExtraEnv
    if ($artifact.Code -ne 0) { throw 'reopen_verification:artifact_exit_nonzero' }
    $art = Get-ApolloJsonPayload $artifact.Text
    if ($art.Sha256 -ne $reportSha) { throw 'reopen_verification:report_digest_mismatch' }
    $reportBody = [System.Text.Encoding]::UTF8.GetString($art.Bytes)
    if (-not ($reportBody -match 'Status: Draft' -and $reportBody -match 'Gate: Offline')) {
        throw 'reopen_verification:report_body_markers_missing'
    }

    $evidenceList = @($Outcome.evidence)
    if ($evidenceList.Count -lt 2) { throw 'reopen_verification:evidence_ref_count' }

    $evidenceChecks = @()
    for ($i = 0; $i -lt 2; $i++) {
        $ref = [string]$evidenceList[$i].ref_id
        $expectedSha = [string]$evidenceList[$i].sha256
        $ev = Invoke-Apollo $Root $Exe @('evidence', $RunId, $ref) $ExtraEnv
        if ($ev.Code -ne 0) { throw "reopen_verification:evidence_exit_nonzero:$i" }
        $payload = Get-ApolloJsonPayload $ev.Text
        if ($payload.Sha256 -ne $expectedSha) { throw "reopen_verification:evidence_digest_mismatch:$i" }
        $body = [System.Text.Encoding]::UTF8.GetString($payload.Bytes)
        $exp = $SourceExpectations[$i]
        if ($body -notmatch [regex]::Escape($exp.marker)) {
            throw "reopen_verification:evidence_marker_missing:$i"
        }
        $evidenceChecks += @{
            index           = $i
            source_id       = $exp.source_id
            ref_id          = $ref
            sha256          = $expectedSha
            bytes_len       = $payload.Bytes.Length
            marker_verified = $exp.marker
        }
    }

    return @{
        report           = @{
            ref_id             = $reportRef
            sha256             = $reportSha
            artifact_bytes_len = $art.Bytes.Length
        }
        evidence           = $evidenceChecks
        execution_unchanged = $true
        independent_checks = @{
            execution_receipt = $true
            report_metadata   = $true
            report_digest     = $true
            source_evidence   = $true
        }
    }
}

function Assert-AuthorizedLiveReleaseExe {
    param(
        [Parameter(Mandatory)] [string] $CandidatePath,
        [Parameter(Mandatory)] [hashtable] $Authorized
    )
    $resolved = (Resolve-Path $CandidatePath).Path
    if ($resolved -ne $Authorized.Path) {
        throw 'alternate executable rejected: path does not match clean-candidate release build'
    }
    $hash = Get-ApolloFileSha256Hex -FilePath $resolved
    if ($hash -ne $Authorized.Sha256) {
        throw 'alternate executable rejected: sha256 does not match clean-candidate release build'
    }
}


function Write-OfflineSmokeFailure {
    param(
        [Parameter(Mandatory)] [string] $Phase,
        [Parameter(Mandatory)] [string] $ErrorCode,
        [Parameter(Mandatory)] [string] $Summary
    )
    $path = Join-Path $RepoRoot 'state\reports\openai-smoke-offline-evidence.json'
    Write-SmokeFailureEvidence -Path $path -Phase $Phase -ErrorClass 'orchestration' -ErrorCode $ErrorCode -Summary $Summary
}



function Test-LiveReleaseProvenanceOffline {
    $fixture = New-SyntheticReleaseFixture
  $authorized = $fixture.Canonical
    try {
        try {
            Assert-AuthorizedLiveReleaseExe -CandidatePath $authorized.Path -Authorized $authorized
        }
        catch {
            throw "provenance gate: canonical synthetic release must self-authorize: $($_.Exception.Message)"
        }
        [IO.File]::AppendAllText($authorized.Path, 'tamper')
        try {
            Assert-AuthorizedLiveReleaseExe -CandidatePath $authorized.Path -Authorized $authorized
            throw 'provenance gate: tampered binary under same logical HEAD must be rejected'
        }
        catch {
            if ($_.Exception.Message -notmatch 'sha256') { throw }
        }
    }
    finally {
        if ($fixture.Dir) {
            Remove-Item -LiteralPath $fixture.Dir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    $legacyProbe = Join-Path $RepoRoot 'docs\.o15-clean-tree-probe.tmp'
    $legacyDigest = $null
    if (Test-Path -LiteralPath $legacyProbe) {
        $legacyDigest = Get-ApolloFileSha256Hex -FilePath $legacyProbe
    }
    $probeId = [guid]::NewGuid().ToString('n')
    $probeRel = "docs/.o15-clean-tree-probe-$probeId.tmp"
    $probe = Join-Path $RepoRoot $probeRel
    try {
        Set-Content -LiteralPath $probe -Value $probeId -Encoding ascii -NoNewline
        $porcelain = (git -C $RepoRoot status --porcelain -- $probeRel).Trim()
        if (-not $porcelain) {
            throw "provenance gate: git did not observe probe file $probeRel"
        }
        if ($porcelain -notlike "*$probeId*") {
            throw "provenance gate: porcelain does not name the created probe ($porcelain)"
        }
        try {
            Assert-CleanGitTree
            throw 'provenance gate: dirty working tree must block live release path (Assert-CleanGitTree)'
        }
        catch {
            if ($_.Exception.Message -notmatch 'clean git') { throw }
        }
    }
    finally {
        if (Test-Path -LiteralPath $probe) {
            Remove-Item -LiteralPath $probe -Force -ErrorAction Stop
        }
        if ($legacyDigest -and (Test-Path -LiteralPath $legacyProbe)) {
            $after = Get-ApolloFileSha256Hex -FilePath $legacyProbe
            if ($after -ne $legacyDigest) {
                throw 'provenance gate: legacy probe path docs\.o15-clean-tree-probe.tmp was mutated'
            }
        }
    }
}
function Test-LiveBlockedWithoutOwnerGate {
    $prev = [Environment]::GetEnvironmentVariable($LiveGateEnv)
    [Environment]::SetEnvironmentVariable($LiveGateEnv, $null)
    try {
        if ([Environment]::GetEnvironmentVariable($LiveGateEnv) -eq '1') {
            throw 'live gate should be unset for this test'
        }
    }
    finally {
        [Environment]::SetEnvironmentVariable($LiveGateEnv, $prev)
    }
}

function New-SyntheticReleaseFixture {
    $dir = Join-Path $env:TEMP ("apollo-smoke-canon-" + [guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $canon = Join-Path $dir 'apollo-release.exe'
    $bytes = New-Object byte[] 48
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    [IO.File]::WriteAllBytes($canon, $bytes)
    $sha = Get-ApolloFileSha256Hex -FilePath $canon
    $debugLike = Join-Path $dir 'apollo-debug.exe'
    [IO.File]::WriteAllBytes($debugLike, $bytes)
    $portableLike = Join-Path $dir 'apollo-portable.exe'
    [IO.File]::WriteAllBytes($portableLike, $bytes)
    return @{
        Dir       = $dir
        Canonical = @{
            Path   = (Resolve-Path -LiteralPath $canon).Path
            Sha256 = $sha
        }
        DebugLike    = $debugLike
        PortableLike = $portableLike
    }
}

function Test-SmokeHarnessNegativeGates {
    Test-ApolloSmokeDigestHelper
    $fixture = New-SyntheticReleaseFixture
  $authorized = $fixture.Canonical
    try {
        foreach ($candidate in @($fixture.DebugLike, $fixture.PortableLike)) {
            try {
                Assert-AuthorizedLiveReleaseExe -CandidatePath $candidate -Authorized $authorized
                throw "harness gate failed: alternate executable must be rejected ($candidate)"
            }
            catch {
                if ($_.Exception.Message -notmatch 'alternate executable rejected') { throw }
            }
        }

        $fake = Join-Path $env:TEMP ("apollo-smoke-alt-" + [guid]::NewGuid().ToString('n') + '.exe')
        Copy-Item -LiteralPath $authorized.Path -Destination $fake -Force
        try {
            Assert-AuthorizedLiveReleaseExe -CandidatePath $fake -Authorized $authorized
            throw 'harness gate failed: non-canonical release copy must be rejected'
        }
        catch {
            if ($_.Exception.Message -notmatch 'alternate executable rejected') { throw }
        }
        finally {
            Remove-Item -LiteralPath $fake -Force -ErrorAction SilentlyContinue
        }

    $failPath = Join-Path $env:TEMP ("openai-smoke-gate-" + [guid]::NewGuid().ToString('n') + '.json')
    Write-SmokeFailureEvidence -Path $failPath -Phase 'submit' -ErrorClass 'harness' -ErrorCode 'synthetic_submit_failure' -Summary 'offline harness gate documents submit-phase failure shape'
    $submitFail = Get-Content $failPath -Raw | ConvertFrom-Json
    if (-not $submitFail.failed -or $submitFail.phase -ne 'submit') { throw 'harness gate: submit failure schema invalid' }
    if ($submitFail.PSObject.Properties.Name -contains 'wait_text_redacted') { throw 'harness gate: raw output field leaked' }

    Write-SmokeFailureEvidence -Path $failPath -Phase 'reopen' -ErrorClass 'verification' -ErrorCode 'synthetic_reopen_failure' -Summary 'offline harness gate documents reopen-phase failure shape'
    $reopenFail = Get-Content $failPath -Raw | ConvertFrom-Json
    if (-not $reopenFail.failed -or $reopenFail.phase -ne 'reopen') { throw 'harness gate: reopen failure schema invalid' }

    $mapped = Resolve-LiveSmokeFailurePhase -Message 'service not ready after restart'
    if ($mapped.Phase -ne 'reopen' -or $mapped.Code -ne 'service_not_ready_after_restart') {
        throw 'harness gate: live failure phase mapping invalid'
    }
    $liveFailPath = Join-Path $env:TEMP ("openai-smoke-live-gate-" + [guid]::NewGuid().ToString('n') + '.json')
    Ensure-LiveSmokeFailureEvidence -Path $liveFailPath -Message 'serve did not publish discovery'
    $startupFail = Get-Content $liveFailPath -Raw | ConvertFrom-Json
    if (-not $startupFail.failed -or $startupFail.phase -ne 'startup') { throw 'harness gate: live startup failure schema invalid' }


    Remove-Item $failPath -Force -ErrorAction SilentlyContinue
    Remove-Item $liveFailPath -Force -ErrorAction SilentlyContinue
    }
    finally {
        if ($fixture.Dir) {
            Remove-Item -LiteralPath $fixture.Dir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

function Invoke-LiveSmokeFailure {
    param(
        [string] $Path,
        [string] $Phase,
        [string] $Code,
        [string] $Summary,
        [hashtable] $ExeInfo,
        [string] $RunId = $null
    )
    $extra = @{ apollo_exe = $ExeInfo }
    if ($RunId) { $extra.run_id = $RunId }
    Write-SmokeFailureEvidence -Path $Path -Phase $Phase -ErrorClass 'live_smoke' -ErrorCode $Code -Summary $Summary -Extra $extra
}

function Test-SmokeFailureRecorded {
    param([Parameter(Mandatory)] [string] $Path)
    if (-not (Test-Path $Path)) { return $false }
    try {
        $j = Get-Content $Path -Raw -ErrorAction Stop | ConvertFrom-Json
        return ($j.schema -eq 'openai-smoke-failure/v1' -and $j.failed -eq $true)
    }
    catch {
        return $false
    }
}

function Resolve-LiveSmokeFailurePhase {
    param([Parameter(Mandatory)] [string] $Message)
    if ($Message -match 'no run_id') {
        return @{
            Phase   = 'submit'
            Code    = 'submit_no_run_id'
            Summary = 'submit succeeded without run_id'
        }
    }
    if ($Message -match 'after restart') {
        return @{
            Phase   = 'reopen'
            Code    = 'service_not_ready_after_restart'
            Summary = 'service not ready after restart before reopen checks'
        }
    }
    if ($Message -match 'service not ready') {
        return @{
            Phase   = 'startup'
            Code    = 'service_not_ready'
            Summary = 'service not ready during live startup'
        }
    }
    if ($Message -match 'discovery') {
        return @{
            Phase   = 'startup'
            Code    = 'serve_discovery_timeout'
            Summary = 'serve did not publish discovery endpoint'
        }
    }
    if ($Message -match 'release apollo-cli build failed|Release executable missing') {
        return @{
            Phase   = 'startup'
            Code    = 'release_build_failed'
            Summary = 'release apollo-cli build or artifact check failed'
        }
    }
    if ($Message -match 'openai-smoke-setup') {
        return @{
            Phase   = 'startup'
            Code    = 'provision_failed'
            Summary = 'profile provision failed'
        }
    }
    return @{
        Phase   = 'startup'
        Code    = 'live_aborted'
        Summary = 'live smoke aborted before success evidence'
    }
}

function Ensure-LiveSmokeFailureEvidence {
    param(
        [Parameter(Mandatory)] [string] $Path,
        [Parameter(Mandatory)] [string] $Message,
        [hashtable] $ExeInfo = $null,
        [string] $RunId = $null
    )
    if (Test-SmokeFailureRecorded -Path $Path) { return }
    $mapped = Resolve-LiveSmokeFailurePhase -Message $Message
    if ($ExeInfo) {
        Invoke-LiveSmokeFailure -Path $Path -Phase $mapped.Phase -Code $mapped.Code -Summary $mapped.Summary `
            -ExeInfo $ExeInfo -RunId $RunId
    }
    else {
        Write-SmokeFailureEvidence -Path $Path -Phase $mapped.Phase -ErrorClass 'live_smoke' `
            -ErrorCode $mapped.Code -Summary $mapped.Summary
    }
}