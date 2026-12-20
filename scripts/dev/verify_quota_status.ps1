<#
.SYNOPSIS
Offline synthetic fixture verifier for scripts/dev/quota-status.ps1 (O1.4).
.DESCRIPTION
Exercises Antigravity quota helper offline against synthetic JSON fixtures and a synthetic
subprocess executable (including bounded timeout and PID-scoped cleanup). Makes zero live
provider or model calls.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$helper = Join-Path $PSScriptRoot 'quota-status.ps1'
if (-not (Test-Path -LiteralPath $helper)) {
    throw "Helper not found: $helper"
}

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("apollo-o14-verify-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null

$passed = 0
$failed = 0

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) {
        throw "ASSERTION FAILED: $Message"
    }
}

function Invoke-Helper {
    param([string[]]$HelperArgs)
    $psExe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $allArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $helper) + $HelperArgs
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $psExe
    $psi.Arguments = (($allArgs | ForEach-Object {
        if ($_ -match '\s') { "`"$_`"" } else { $_ }
    }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()
    $proc.WaitForExit()
    $sw.Stop()

    return [pscustomobject]@{
        ExitCode  = $proc.ExitCode
        Stdout    = $stdoutTask.Result.Trim()
        Stderr    = $stderrTask.Result.Trim()
        ElapsedMs = $sw.ElapsedMilliseconds
    }
}

function Write-FixtureJson {
    param([string]$Name, [hashtable]$Data)
    $path = Join-Path $tempRoot "$Name.json"
    $Data | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $path -Encoding UTF8
    return $path
}

function Run-Case {
    param([string]$Name, [scriptblock]$Body)
    try {
        & $Body
        $script:passed++
        Write-Output "PASS $Name"
    } catch {
        $script:failed++
        Write-Output "FAIL $Name : $($_.Exception.Message)"
    }
}

try {
    # 1. Independent quota windows: Gemini weekly-exhausted + 5h projected; Claude/GPT untouched; redaction check.
    Run-Case 'agy_independent_windows_and_redaction' {
        $fx = Write-FixtureJson 'independent' @{
            version_stdout = 'agy v1.6.1'
            usage_exit_code = 0
            usage_stdout = @{
                response = "RAW-RESPONSE-CANARY alice.secret@example.com ya29.secret-oauth-token"
                usage = @{ input_tokens = 0; output_tokens = 0 }
                num_turns = 0
                command = @{
                    data = @{
                        account_email = 'alice.secret@example.com'
                        groups = @(
                            @{
                                name = 'Gemini Models'
                                buckets = @(
                                    @{ id = 'gemini-weekly'; window = 'weekly'; remaining_fraction = 0.003476; reset_time = '2026-12-20T08:32:13Z' },
                                    @{ id = 'gemini-5h'; window = '5h'; remaining_fraction = 1.0; reset_time = '2026-12-19T14:08:49Z' }
                                )
                            },
                            @{
                                name = 'Claude and GPT models'
                                buckets = @(
                                    @{ id = '3p-weekly'; window = 'weekly'; remaining_fraction = 1.0 },
                                    @{ id = '3p-5h'; window = '5h'; remaining_fraction = 1.0 }
                                )
                            }
                        )
                    }
                }
            }
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 10) "expected exit 10, got $($r.ExitCode)"
        Assert-True ($r.Stdout -notmatch 'RAW-RESPONSE-CANARY') 'raw response leaked'
        Assert-True ($r.Stdout -notmatch 'alice\.secret@example\.com') 'email leaked'
        Assert-True ($r.Stdout -notmatch 'ya29\.secret-oauth-token') 'token leaked'
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.schema -eq 'apollo.quota.dev/0') "schema=$($obj.schema)"
        Assert-True ($obj.cli_version -eq '1.6.1') "cli_version=$($obj.cli_version)"
        Assert-True ($obj.status -eq 'limited') "status=$($obj.status)"
        Assert-True ($obj.groups.Count -eq 2) "groups=$($obj.groups.Count)"
        Assert-True ($obj.groups[0].status -eq 'blocked') "g0 status=$($obj.groups[0].status)"
        Assert-True ($obj.groups[0].blocked_until -eq '2026-12-20T08:32:13Z') "blocked_until=$($obj.groups[0].blocked_until)"
        Assert-True ($obj.groups[0].buckets[0].remaining_pct -eq 0.35) "pct=$($obj.groups[0].buckets[0].remaining_pct)"
        Assert-True ($obj.groups[0].buckets[0].reset_kind -eq 'fixed') "b0 reset_kind=$($obj.groups[0].buckets[0].reset_kind)"
        Assert-True ($obj.groups[0].buckets[1].reset_kind -eq 'projected') "b1 reset_kind=$($obj.groups[0].buckets[1].reset_kind)"
        Assert-True ($obj.groups[1].status -eq 'ready') "g1 status=$($obj.groups[1].status)"
        Assert-True ($obj.groups[1].buckets[0].reset_kind -eq 'unknown') "g1 b0 reset_kind=$($obj.groups[1].buckets[0].reset_kind)"
    }

    # 2. All groups blocked -> status blocked, exit 10.
    Run-Case 'agy_all_groups_blocked' {
        $fx = Write-FixtureJson 'all_blocked' @{
            version_stdout = '1.6.1'
            usage_stdout = @{
                command = @{
                    data = @{
                        groups = @(
                            @{
                                name = 'Gemini Models'
                                buckets = @(
                                    @{ window = 'weekly'; remaining_fraction = 0.0; reset_time = '2026-12-20T08:32:13Z' }
                                )
                            }
                        )
                    }
                }
            }
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 10) "exit=$($r.ExitCode)"
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.status -eq 'blocked') "status=$($obj.status)"
    }

    # 3. All untouched with no reset_time + extra unknown keys -> ready, exit 0, reset_kind unknown.
    Run-Case 'agy_untouched_and_extra_unknown_keys' {
        $fx = Write-FixtureJson 'untouched' @{
            version_stdout = '1.6.1'
            usage_stdout = @{
                extra_top_level = @{ nested = 123 }
                command = @{
                    data = @{
                        future_field = 'ignored'
                        groups = @(
                            @{
                                name = 'Gemini Models'
                                extra_group_key = $true
                                buckets = @(
                                    @{ window = 'weekly'; remaining_fraction = 1.0; extra_bucket = 'x' },
                                    @{ window = '5h'; remaining_fraction = 1.0 }
                                )
                            }
                        )
                    }
                }
            }
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 0) "exit=$($r.ExitCode)"
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.status -eq 'ready') "status=$($obj.status)"
        Assert-True ($obj.groups[0].buckets[0].reset_kind -eq 'unknown') 'expected unknown reset_kind'
        Assert-True ($r.Stdout -notmatch 'future_field') 'extra keys must not leak'
    }

    # 4. Missing fields (missing remaining_fraction and missing groups) -> unknown, exit 30.
    Run-Case 'agy_missing_fields' {
        $fx1 = Write-FixtureJson 'missing_fraction' @{
            version_stdout = '1.6.1'
            usage_stdout = @{
                command = @{
                    data = @{
                        groups = @(
                            @{
                                name = 'Gemini Models'
                                buckets = @(
                                    @{ window = 'weekly' }
                                )
                            }
                        )
                    }
                }
            }
        }
        $r1 = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx1)
        Assert-True ($r1.ExitCode -eq 30) "exit1=$($r1.ExitCode)"
        $o1 = $r1.Stdout | ConvertFrom-Json
        Assert-True ($o1.status -eq 'unknown') "status1=$($o1.status)"

        $fx2 = Write-FixtureJson 'missing_groups' @{
            version_stdout = '1.6.1'
            usage_stdout = @{ command = @{ data = @{} } }
        }
        $r2 = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx2)
        Assert-True ($r2.ExitCode -eq 30) "exit2=$($r2.ExitCode)"
        $o2 = $r2.Stdout | ConvertFrom-Json
        Assert-True ($o2.status -eq 'unknown') "status2=$($o2.status)"
    }

    # 5. Gemini API-key unavailable -> api_key, exit 20, raw stderr redacted/omitted.
    Run-Case 'agy_api_key_unavailable' {
        $fx = Write-FixtureJson 'api_key' @{
            version_stdout = '1.6.1'
            usage_exit_code = 1
            usage_stdout = ''
            usage_stderr = 'agy usage is not available when you sign in with a Gemini API key (AIzaSySecretKey123456)'
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 20) "exit=$($r.ExitCode)"
        Assert-True ($r.Stdout -notmatch 'AIzaSySecretKey123456') 'api key leaked'
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.status -eq 'api_key') "status=$($obj.status)"
    }

    # 6. Signed-out explicit text -> signed_out (exit 20); unknown non-zero text -> unknown (exit 30), never ready.
    Run-Case 'agy_signed_out_and_unknown_auth_shape' {
        $fx1 = Write-FixtureJson 'signed_out' @{
            version_stdout = '1.6.1'
            usage_exit_code = 1
            usage_stderr = 'Not signed in. Run agy login to authenticate.'
        }
        $r1 = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx1)
        Assert-True ($r1.ExitCode -eq 20) "exit1=$($r1.ExitCode)"
        $o1 = $r1.Stdout | ConvertFrom-Json
        Assert-True ($o1.status -eq 'signed_out') "status1=$($o1.status)"

        $fx2 = Write-FixtureJson 'signed_out_unknown_shape' @{
            version_stdout = '1.6.1'
            usage_exit_code = 1
            usage_stderr = 'error code E_AUTH_999'
        }
        $r2 = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx2)
        Assert-True ($r2.ExitCode -eq 30) "exit2=$($r2.ExitCode)"
        $o2 = $r2.Stdout | ConvertFrom-Json
        Assert-True ($o2.status -eq 'unknown') "status2=$($o2.status)"
    }

    # 7. Unsupported version (1.5.21 < 1.5.22) -> unsupported_version, exit 30.
    Run-Case 'agy_unsupported_version' {
        $fx = Write-FixtureJson 'old_version' @{
            version_stdout = 'agy v1.5.21'
            usage_stdout = @{ command = @{ data = @{ groups = @() } } }
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 30) "exit=$($r.ExitCode)"
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.status -eq 'unsupported_version') "status=$($obj.status)"
        Assert-True ($obj.cli_version -eq '1.5.21') "cli_version=$($obj.cli_version)"
    }

    # 8. Non-JSON stdout -> error, exit 40, raw stdout not retained.
    Run-Case 'agy_non_json_stdout' {
        $fx = Write-FixtureJson 'non_json' @{
            version_stdout = '1.6.1'
            usage_exit_code = 0
            usage_stdout = 'NOT-JSON-SECRET-PAYLOAD bob@example.com'
        }
        $r = Invoke-Helper @('-Provider', 'agy', '-Json', '-Fixture', $fx)
        Assert-True ($r.ExitCode -eq 40) "exit=$($r.ExitCode)"
        Assert-True ($r.Stdout -notmatch 'NOT-JSON-SECRET-PAYLOAD') 'raw stdout leaked'
        Assert-True ($r.Stdout -notmatch 'bob@example\.com') 'email leaked'
        $obj = $r.Stdout | ConvertFrom-Json
        Assert-True ($obj.status -eq 'error') "status=$($obj.status)"
    }

    # 9. Real subprocess: zero model calls + bounded timeout kills only its own child PID.
    Run-Case 'agy_subprocess_zero_model_calls_and_bounded_timeout' {
        $auditLog = Join-Path $tempRoot 'subprocess-calls.log'
        $fakeExe = Join-Path $tempRoot 'fake-agy.cmd'
        $modeFile = Join-Path $tempRoot 'mode.txt'
        @"
@echo off
echo ARGS=%*>>"$auditLog"
if "%1"=="--version" (
  echo agy v1.6.1
  exit /b 0
)
set /p MODE=<"$modeFile"
if "%MODE%"=="sleep" (
  powershell -NoProfile -Command "Start-Sleep -Seconds 30"
  exit /b 0
)
echo {"response":"RAW-SUBPROC-CANARY","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":0.75,"reset_time":"2026-12-25T00:00:00Z"},{"window":"5h","remaining_fraction":1.0,"reset_time":"2026-12-21T08:00:00Z"}]}]}}}
exit /b 0
"@ | Set-Content -LiteralPath $fakeExe -Encoding ASCII

        # 9a. Normal read-only subprocess run (also verifies text mode).
        'ok' | Set-Content -LiteralPath $modeFile -Encoding ASCII
        $rOk = Invoke-Helper @('-Provider', 'agy', '-Executable', $fakeExe, '-TimeoutSec', '5', '-Json')
        Assert-True ($rOk.ExitCode -eq 0) "subproc ok exit=$($rOk.ExitCode)"
        Assert-True ($rOk.Stdout -notmatch 'RAW-SUBPROC-CANARY') 'raw response leaked'
        $oOk = $rOk.Stdout | ConvertFrom-Json
        Assert-True ($oOk.status -eq 'ready') "subproc status=$($oOk.status)"
        $calls = @(Get-Content -LiteralPath $auditLog)
        Assert-True ($calls.Count -eq 2) "expected 2 calls, got $($calls.Count)"
        Assert-True ($calls[0] -eq 'ARGS=--version') "call0=$($calls[0])"
        Assert-True ($calls[1] -eq 'ARGS=usage --json') "call1=$($calls[1])"
        foreach ($c in $calls) {
            Assert-True ($c -notmatch '(^|\s)(-p|--prompt|login|consume)\b') "forbidden call: $c"
        }

        # 9b. Text output mode (no -Json).
        $rText = Invoke-Helper @('-Provider', 'agy', '-Executable', $fakeExe, '-TimeoutSec', '5')
        Assert-True ($rText.ExitCode -eq 0) "text exit=$($rText.ExitCode)"
        Assert-True ($rText.Stdout -match '^agy 1\.6\.1 status=ready') "text=$($rText.Stdout)"

        # 9c. Bounded timeout with unrelated sibling process untouched.
        'sleep' | Set-Content -LiteralPath $modeFile -Encoding ASCII
        $sibling = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe') `
            -ArgumentList @('-NoProfile', '-Command', 'Start-Sleep -Seconds 30') -PassThru -WindowStyle Hidden
        try {
            $rTo = Invoke-Helper @('-Provider', 'agy', '-Executable', $fakeExe, '-TimeoutSec', '2', '-Json')
            Assert-True ($rTo.ExitCode -eq 40) "timeout exit=$($rTo.ExitCode)"
            Assert-True ($rTo.ElapsedMs -lt 10000) "timeout took too long: $($rTo.ElapsedMs)ms"
            $oTo = $rTo.Stdout | ConvertFrom-Json
            Assert-True ($oTo.status -eq 'error') "timeout status=$($oTo.status)"
            Assert-True (-not $sibling.HasExited) 'unrelated sibling process must not be killed'
        } finally {
            if (-not $sibling.HasExited) {
                $sibling.Kill()
                $sibling.WaitForExit()
            }
        }
    }

    # 10. Codex and Claude remain deferred/unsupported.
    Run-Case 'codex_deferred_and_claude_unsupported' {
        $rCodex = Invoke-Helper @('-Provider', 'codex', '-Json')
        Assert-True ($rCodex.ExitCode -eq 30) "codex exit=$($rCodex.ExitCode)"
        $oCodex = $rCodex.Stdout | ConvertFrom-Json
        Assert-True ($oCodex.status -eq 'unknown') "codex status=$($oCodex.status)"

        $rClaude = Invoke-Helper @('-Provider', 'claude', '-Json')
        Assert-True ($rClaude.ExitCode -eq 30) "claude exit=$($rClaude.ExitCode)"
        $oClaude = $rClaude.Stdout | ConvertFrom-Json
        Assert-True ($oClaude.status -eq 'unknown') "claude status=$($oClaude.status)"
    }
} finally {
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Output "SUMMARY: passed=$passed failed=$failed"
if ($failed -gt 0) { exit 1 }
exit 0
