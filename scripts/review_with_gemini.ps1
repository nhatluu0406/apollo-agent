<#
.SYNOPSIS
Run a Gemini review of a committed Apollo candidate and save its Markdown report.
.EXAMPLE
.\scripts\review_with_gemini.ps1 -Candidate abc1234 -BriefPath state/reports/review-brief.md
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidatePattern('^[0-9a-fA-F]{7,40}$')]
    [string]$Candidate,

    [Parameter(Mandatory)]
    [string]$BriefPath
)

$ErrorActionPreference = 'Stop'
$brief = Get-Content -LiteralPath $BriefPath -Raw -Encoding UTF8
if ([string]::IsNullOrWhiteSpace($brief)) {
    throw 'The review brief is empty.'
}
$agy = Get-Command agy -CommandType Application -ErrorAction Stop | Select-Object -First 1

Push-Location (Join-Path $PSScriptRoot '..')
$reviewLock = $null
try {
    $sha = git rev-parse --verify "$Candidate^{commit}"
    if ($LASTEXITCODE -ne 0) { throw "Unknown candidate commit $Candidate." }
    $head = git rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -ne $sha) {
        throw "Check out candidate $sha before starting its review."
    }
    $changes = git status --porcelain
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Review requires a clean working tree and index.' }

    $reports = Join-Path (Get-Location) 'state/reports'
    New-Item -ItemType Directory -Path $reports -Force | Out-Null
    try {
        $reviewLock = [System.IO.File]::Open(
            (Join-Path $reports 'gemini-review.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [System.IO.IOException] {
        throw 'Could not acquire the Gemini report lock. Confirm no review is already running.'
    }
    $report = Join-Path $reports 'gemini.md'

    $prompt = @"
Independently review Apollo commit $sha using the scope and verification commands below.
Check HEAD before running the commands. Use synthetic data and leave source, Git state,
preview data, and reports unchanged. Return the report in your final response in English.
Start with these two plain lines, using one actual verdict:
VERDICT: <PASS|FAIL|BLOCKED>
SHA: $sha
Then list the commands you actually ran, their results, and any findings or unrun checks.
Use BLOCKED when you cannot execute a required check. A plan or a reported result from
another agent does not count as execution. This response format overrides the brief.

Review brief:
$brief
"@
    $request = @{ event = 'user'; message = @{ content = $prompt } } | ConvertTo-Json -Compress

    # Explicit UTF-8 without BOM keeps Windows PowerShell from altering the JSON input stream.
    $capture = Join-Path $reports ('agy-' + [guid]::NewGuid())
    $inputPath = "$capture-input.jsonl"
    $stdout = "$capture-events.jsonl"
    $stderr = "$capture-stderr.log"
    $blocker = $null
    try {
        [System.IO.File]::WriteAllText($inputPath, $request + "`n", [System.Text.UTF8Encoding]::new($false))
        $flags = '--mode auto --sandbox --model gemini-4-neon-high --effort high ' +
            '--print-timeout 15m --input-format stream-json --output-format stream-json'
        $process = Start-Process -FilePath $agy.Source -ArgumentList $flags -WindowStyle Hidden `
            -WorkingDirectory (Get-Location).Path -RedirectStandardInput $inputPath -RedirectStandardOutput $stdout `
            -RedirectStandardError $stderr -PassThru
        # Keep the process handle available so Windows PowerShell can read the exit code.
        $null = $process.Handle
        $exitDeadlineMs = [int][TimeSpan]::FromMinutes(16).TotalMilliseconds
        if ($process.WaitForExit($exitDeadlineMs)) {
            $runExit = $process.ExitCode
        } else {
            if (-not $process.HasExited) { $process.Kill() }
            $null = $process.WaitForExit(5000)
            $blocker = 'Antigravity did not exit within 16 minutes. See agy-events.jsonl and agy-stderr.log.'
        }
    } finally {
        if (Test-Path -LiteralPath $inputPath) { Remove-Item -LiteralPath $inputPath }
    }

    $head = git rev-parse HEAD
    if ($LASTEXITCODE -ne 0) { throw 'Could not recheck HEAD after the review.' }
    $changes = git status --porcelain
    if ($LASTEXITCODE -ne 0 -or $head -ne $sha -or $changes) {
        $blocker = 'The checkout or index changed during review. Inspect the working tree.'
    } elseif (-not $blocker -and $runExit -ne 0) {
        $blocker = "Antigravity exited with code $runExit. See agy-stderr.log."
    } elseif (-not $blocker) {
        try {
            $results = @(Get-Content -LiteralPath $stdout -Encoding UTF8 | ForEach-Object {
                $event = ConvertFrom-Json -InputObject $_
                if ($event.event -eq 'result') { $event.result }
            })
        } catch {
            $blocker = 'Antigravity returned a malformed event stream. See agy-events.jsonl and agy-stderr.log.'
        }
        if (-not $blocker) {
            $pattern = "\AVERDICT: (PASS|FAIL|BLOCKED)\r?\nSHA: $sha\r?\n\s*\S"
            if ($results.Count -gt 1) {
                $blocker = 'Antigravity returned multiple terminal results for one review. See agy-events.jsonl.'
            } elseif ($results.Count -eq 0 -or $results[0].status -ne 'SUCCESS' -or
                ([string]$results[0].response).Trim() -cnotmatch $pattern) {
                $blocker = 'Gemini did not return a complete review for this SHA. See agy-events.jsonl and agy-stderr.log.'
            } else {
                $verdict = $Matches[1]
                $results[0].response.Trim() | Set-Content -LiteralPath $report -Encoding UTF8
            }
        }
    }

    if ($blocker) {
        @("VERDICT: BLOCKED", "SHA: $sha", '', "Runner diagnostic: $blocker") |
            Set-Content -LiteralPath $report -Encoding UTF8
        $verdict = 'BLOCKED'
    }
    Move-Item -LiteralPath $stdout -Destination (Join-Path $reports 'agy-events.jsonl') -Force
    Move-Item -LiteralPath $stderr -Destination (Join-Path $reports 'agy-stderr.log') -Force
    Write-Output "$verdict $sha state/reports/gemini.md"
    if ($verdict -ne 'PASS') { exit 1 }
    exit 0
} finally {
    if ($null -ne $reviewLock) { $reviewLock.Dispose() }
    Pop-Location
}
