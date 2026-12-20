<#
.SYNOPSIS
One-shot, read-only developer quota status helper (O1.4).
.DESCRIPTION
Reads local CLI quota status using documented read-only commands with zero model calls.
Currently implements Antigravity (`agy --version` and `agy usage --json`). Codex integration
remains pending its own qualification prerequisites; Claude Code has no zero-call quota read.
Normalized output is redacted and never retains raw provider responses.
.EXAMPLE
.\scripts\dev\quota-status.ps1 -Provider agy -Json
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('agy', 'codex', 'claude')]
    [string]$Provider,

    [switch]$Json,

    [ValidateRange(1, 120)]
    [int]$TimeoutSec = 20,

    [string]$Executable,

    [string]$Fixture
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$SCHEMA = 'apollo.quota.dev/0'
$MIN_AGY_VERSION = [version]'1.5.22'
$EXHAUSTED_THRESHOLD = 0.005

function Get-ExitCodeForStatus {
    param([string]$Status)
    switch ($Status) {
        'ready'               { return 0 }
        'limited'             { return 10 }
        'blocked'             { return 10 }
        'signed_out'          { return 20 }
        'api_key'             { return 20 }
        'unsupported_version' { return 30 }
        'unknown'             { return 30 }
        default               { return 40 }
    }
}

function Redact-Message {
    param([string]$Text)
    if ([string]::IsNullOrWhiteSpace($Text)) { return '' }
    $clean = $Text -replace '[\r\n]+', ' '
    $clean = $clean -replace '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}', '[redacted-email]'
    $clean = $clean -replace '(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]+', '$1[redacted-token]'
    $clean = $clean -replace '\b(ya29\.[A-Za-z0-9._-]+|AIza[A-Za-z0-9_-]+|sk-[A-Za-z0-9_-]+)\b', '[redacted-token]'
    $clean = $clean -replace '[A-Za-z]:\\Users\\[^\\\s"''<>|]+', '[redacted-user-path]'
    if ($clean.Length -gt 160) {
        $clean = $clean.Substring(0, 160)
    }
    return $clean.Trim()
}

function New-QuotaResult {
    param(
        [string]$ProviderName,
        [AllowNull()][string]$CliVersion = $null,
        [string]$Source = '',
        [string]$Status = 'unknown',
        [AllowNull()]$OrdinaryUsageAllowed = $null,
        [object[]]$Groups = @(),
        [string]$PaidFallback = 'unknown',
        [string[]]$Errors = @()
    )
    $redactedErrors = @()
    foreach ($err in $Errors) {
        if (-not [string]::IsNullOrWhiteSpace($err)) {
            $redactedErrors += (Redact-Message $err)
        }
    }
    return [ordered]@{
        schema                 = $SCHEMA
        provider               = $ProviderName
        cli_version            = $CliVersion
        observed_at            = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        source                 = $Source
        status                 = $Status
        ordinary_usage_allowed = $OrdinaryUsageAllowed
        groups                 = @($Groups)
        paid_fallback          = $PaidFallback
        errors                 = @($redactedErrors)
    }
}

function Write-QuotaOutput {
    param([System.Collections.IDictionary]$Result)
    if ($Json) {
        $Result | ConvertTo-Json -Depth 8 -Compress
    } else {
        $ver = if ($Result.cli_version) { $Result.cli_version } else { 'unknown' }
        $groupParts = @()
        foreach ($g in $Result.groups) {
            $bucketParts = @()
            foreach ($b in $g.buckets) {
                $pct = if ($null -ne $b.remaining_pct) { "$($b.remaining_pct)%" } else { 'unknown' }
                $bucketParts += "$($b.window)=$pct($($b.reset_kind))"
            }
            $groupParts += "$($g.group):$($g.status)[$($bucketParts -join ',')]"
        }
        $summary = "$($Result.provider) $ver status=$($Result.status)"
        if ($groupParts.Count -gt 0) {
            $summary += " $($groupParts -join '; ')"
        }
        if ($Result.errors.Count -gt 0) {
            $summary += " errors=$($Result.errors -join ', ')"
        }
        Write-Output $summary
    }
}

function Parse-SemVer {
    param([string]$Text)
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $m = [regex]::Match($Text, '(?<![0-9.])v?(\d+)\.(\d+)\.(\d+)\b')
    if (-not $m.Success) { return $null }
    return [version]::new(
        [int]$m.Groups[1].Value,
        [int]$m.Groups[2].Value,
        [int]$m.Groups[3].Value
    )
}

function Parse-IsoTimestamp {
    param($Value)
    if ($null -eq $Value) { return $null }
    $s = [string]$Value
    if ([string]::IsNullOrWhiteSpace($s)) { return $null }
    $dto = [DateTimeOffset]::MinValue
    if ([DateTimeOffset]::TryParse($s, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::AssumeUniversal, [ref]$dto)) {
        return $dto.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    }
    return $null
}

$jobType = 'ApolloQuotaDevJob'
if (-not ($jobType -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class ApolloQuotaDevJob {
    [StructLayout(LayoutKind.Sequential)]
    struct IO_COUNTERS {
        public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount;
        public ulong ReadTransferCount, WriteTransferCount, OtherTransferCount;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
        public long PerProcessUserTimeLimit, PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
        public IO_COUNTERS IoInfo;
        public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
    }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateJobObject(IntPtr lpJobAttributes, string lpName);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetInformationJobObject(IntPtr hJob, int infoClass, ref JOBOBJECT_EXTENDED_LIMIT_INFORMATION lpInfo, uint cbInfo);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool AssignProcessToJobObject(IntPtr hJob, IntPtr hProcess);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr hObject);

    public static IntPtr CreateKillOnClose() {
        IntPtr job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero) return IntPtr.Zero;
        var info = new JOBOBJECT_EXTENDED_LIMIT_INFORMATION();
        info.BasicLimitInformation.LimitFlags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if (!SetInformationJobObject(job, 9, ref info, (uint)Marshal.SizeOf(info))) {
            CloseHandle(job);
            return IntPtr.Zero;
        }
        return job;
    }
    public static bool Assign(IntPtr job, IntPtr processHandle) {
        if (job == IntPtr.Zero || processHandle == IntPtr.Zero) return false;
        return AssignProcessToJobObject(job, processHandle);
    }
}
"@
}

function Invoke-BoundedProcess {
    param(
        [string]$FilePath,
        [string[]]$Arguments,
        [int]$TimeoutSeconds
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    if ($FilePath -match '\.(cmd|bat)$') {
        $psi.FileName = Join-Path $env:SystemRoot 'System32\cmd.exe'
        $argStr = ($Arguments | ForEach-Object {
            if ($_ -match '\s') { "`"$_`"" } else { $_ }
        }) -join ' '
        $psi.Arguments = "/d /c `"`"$FilePath`" $argStr`""
    } else {
        $psi.FileName = $FilePath
        $psi.Arguments = (($Arguments | ForEach-Object {
            if ($_ -match '\s') { "`"$_`"" } else { $_ }
        }) -join ' ')
    }
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.RedirectStandardInput = $true

    $job = [ApolloQuotaDevJob]::CreateKillOnClose()
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    try {
        [void]$proc.Start()
        if ($job -ne [IntPtr]::Zero) {
            [void][ApolloQuotaDevJob]::Assign($job, $proc.Handle)
        }
    } catch {
        if ($job -ne [IntPtr]::Zero) { [void][ApolloQuotaDevJob]::CloseHandle($job) }
        return [pscustomobject]@{
            Started  = $false
            TimedOut = $false
            ExitCode = -1
            Stdout   = ''
            Stderr   = ''
            ChildPid = 0
            Error    = 'spawn_failed'
        }
    }

    $childPid = $proc.Id
    try {
        $proc.StandardInput.Close()
    } catch {}

    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()

    $exited = $proc.WaitForExit($TimeoutSeconds * 1000)
    if (-not $exited) {
        # Kill only the child process tree started by this helper via its Job Object.
        try {
            if ($job -ne [IntPtr]::Zero) {
                [void][ApolloQuotaDevJob]::CloseHandle($job)
                $job = [IntPtr]::Zero
            }
            if (-not $proc.HasExited) {
                $proc.Kill()
            }
            [void]$proc.WaitForExit(3000)
        } catch {}
        return [pscustomobject]@{
            Started  = $true
            TimedOut = $true
            ExitCode = -1
            Stdout   = ''
            Stderr   = ''
            ChildPid = $childPid
            Error    = 'timeout'
        }
    }

    $stdout = if ($stdoutTask.Wait(2000)) { $stdoutTask.Result } else { '' }
    $stderr = if ($stderrTask.Wait(2000)) { $stderrTask.Result } else { '' }
    if ($job -ne [IntPtr]::Zero) { [void][ApolloQuotaDevJob]::CloseHandle($job) }
    return [pscustomobject]@{
        Started  = $true
        TimedOut = $false
        ExitCode = $proc.ExitCode
        Stdout   = $stdout
        Stderr   = $stderr
        ChildPid = $childPid
        Error    = $null
    }
}

function Normalize-AgyUsagePayload {
    param(
        [string]$CliVersion,
        [int]$ExitCode,
        [string]$Stdout,
        [string]$Stderr,
        [bool]$TimedOut
    )
    $source = 'agy usage --json'

    if ($TimedOut) {
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'error' -Errors @('usage_probe_timeout')
    }

    $combined = "$Stdout`n$Stderr"
    if ($combined -match '(?i)(gemini\s+api\s+key|api[\s_-]?key.*(not\s+available|unavailable|unsupported))') {
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'api_key' -Errors @('api_key_auth_unsupported')
    }
    if ($combined -match '(?i)(not\s+signed\s+in|signed\s+out|login\s+required|unauthenticated|run\s+[`''"]?agy\s+login)') {
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'signed_out' -Errors @('not_signed_in')
    }

    if ($ExitCode -ne 0) {
        if ([string]::IsNullOrWhiteSpace($Stdout)) {
            return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
                -Status 'unknown' -Errors @("usage_probe_exit_$ExitCode")
        }
    }

    $parsed = $null
    try {
        $parsed = $Stdout | ConvertFrom-Json -ErrorAction Stop
    } catch {
        if ($ExitCode -ne 0) {
            return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
                -Status 'unknown' -Errors @("usage_probe_exit_$ExitCode")
        }
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'error' -Errors @('invalid_json_output')
    }

    if ($null -eq $parsed) {
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'error' -Errors @('empty_json_output')
    }

    # Ignore `response` text table and extra unknown keys; read only `command.data.groups`.
    $rawGroups = $null
    if ($parsed.PSObject.Properties['command'] -and $null -ne $parsed.command -and
        $parsed.command.PSObject.Properties['data'] -and $null -ne $parsed.command.data -and
        $parsed.command.data.PSObject.Properties['groups']) {
        $rawGroups = @($parsed.command.data.groups)
    }

    if ($null -eq $rawGroups -or $rawGroups.Count -eq 0) {
        return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
            -Status 'unknown' -Errors @('missing_quota_groups')
    }

    $normalizedGroups = @()
    $anyBlocked = $false
    $allBlocked = $true
    $anyUnknown = $false

    foreach ($g in $rawGroups) {
        if ($null -eq $g) {
            $anyUnknown = $true
            $allBlocked = $false
            continue
        }
        $groupName = $null
        foreach ($prop in @('name', 'group', 'id')) {
            if ($g.PSObject.Properties[$prop] -and -not [string]::IsNullOrWhiteSpace([string]$g.$prop)) {
                $groupName = [string]$g.$prop
                break
            }
        }
        if (-not $groupName) { $groupName = 'unknown' }

        $rawBuckets = @()
        if ($g.PSObject.Properties['buckets'] -and $null -ne $g.buckets) {
            $rawBuckets = @($g.buckets)
        }

        $buckets = @()
        $groupBlocked = $false
        $groupUnknown = ($rawBuckets.Count -eq 0)
        $blockedUntil = $null

        foreach ($b in $rawBuckets) {
            if ($null -eq $b) {
                $groupUnknown = $true
                continue
            }
            $windowRaw = if ($b.PSObject.Properties['window']) { [string]$b.window } else { '' }
            $window = switch ($windowRaw.ToLowerInvariant()) {
                '5h'     { '5h' }
                'weekly' { 'weekly' }
                default  { 'other' }
            }

            $fraction = $null
            $remainingPct = $null
            if ($b.PSObject.Properties['remaining_fraction'] -and $null -ne $b.remaining_fraction) {
                $parsedFrac = 0.0
                if ([double]::TryParse([string]$b.remaining_fraction, [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$parsedFrac)) {
                    if ($parsedFrac -ge 0.0 -and $parsedFrac -le 1.0) {
                        $fraction = $parsedFrac
                        $remainingPct = [Math]::Round($parsedFrac * 100.0, 2)
                    }
                }
            }

            $resetsAt = if ($b.PSObject.Properties['reset_time']) {
                Parse-IsoTimestamp $b.reset_time
            } else {
                $null
            }

            $resetKind = if ($null -eq $resetsAt) {
                'unknown'
            } elseif ($window -eq '5h' -and $null -ne $fraction -and $fraction -ge 1.0) {
                'projected'
            } else {
                'fixed'
            }

            if ($null -eq $fraction) {
                $groupUnknown = $true
            } elseif ($fraction -le $EXHAUSTED_THRESHOLD) {
                $groupBlocked = $true
                if ($null -ne $resetsAt) {
                    if ($null -eq $blockedUntil -or [DateTimeOffset]::Parse($resetsAt) -gt [DateTimeOffset]::Parse($blockedUntil)) {
                        $blockedUntil = $resetsAt
                    }
                }
            }

            $buckets += [ordered]@{
                window        = $window
                remaining_pct = $remainingPct
                resets_at     = $resetsAt
                reset_kind    = $resetKind
            }
        }

        $groupStatus = if ($groupBlocked) {
            'blocked'
        } elseif ($groupUnknown) {
            'unknown'
        } else {
            'ready'
        }

        if ($groupStatus -eq 'blocked') {
            $anyBlocked = $true
        } else {
            $allBlocked = $false
            if ($groupStatus -eq 'unknown') {
                $anyUnknown = $true
            }
        }

        $normalizedGroups += [ordered]@{
            group         = $groupName
            status        = $groupStatus
            blocked_until = $blockedUntil
            buckets       = @($buckets)
        }
    }

    $overallStatus = if ($normalizedGroups.Count -eq 0) {
        'unknown'
    } elseif ($allBlocked) {
        'blocked'
    } elseif ($anyBlocked) {
        'limited'
    } elseif ($anyUnknown) {
        'unknown'
    } else {
        'ready'
    }

    return New-QuotaResult -ProviderName 'agy' -CliVersion $CliVersion -Source $source `
        -Status $overallStatus -OrdinaryUsageAllowed $null -Groups $normalizedGroups -PaidFallback 'unknown'
}

# --- Provider dispatch ---

if ($Provider -eq 'codex') {
    $res = New-QuotaResult -ProviderName 'codex' -Source '' -Status 'unknown' `
        -Errors @('codex_integration_pending_prerequisites')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

if ($Provider -eq 'claude') {
    $res = New-QuotaResult -ProviderName 'claude' -Source '' -Status 'unknown' `
        -Errors @('unsupported: no zero-call quota read')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

# --- Antigravity (`agy`) ---

if (-not [string]::IsNullOrWhiteSpace($Fixture)) {
    if (-not (Test-Path -LiteralPath $Fixture)) {
        $res = New-QuotaResult -ProviderName 'agy' -Source 'fixture' -Status 'error' -Errors @('fixture_not_found')
        Write-QuotaOutput $res
        exit (Get-ExitCodeForStatus $res.status)
    }
    $fx = Get-Content -LiteralPath $Fixture -Raw -Encoding UTF8 | ConvertFrom-Json
    $verOut = if ($fx.PSObject.Properties['version_stdout']) { [string]$fx.version_stdout } else { '' }
    $verTimedOut = [bool]($fx.PSObject.Properties['version_timeout'] -and $fx.version_timeout)
    if ($verTimedOut) {
        $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'error' -Errors @('version_probe_timeout')
        Write-QuotaOutput $res
        exit (Get-ExitCodeForStatus $res.status)
    }
    $semver = Parse-SemVer $verOut
    if ($null -eq $semver) {
        $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'unknown' -Errors @('version_unparseable')
        Write-QuotaOutput $res
        exit (Get-ExitCodeForStatus $res.status)
    }
    if ($semver -lt $MIN_AGY_VERSION) {
        $res = New-QuotaResult -ProviderName 'agy' -CliVersion $semver.ToString() -Source 'agy --version' `
            -Status 'unsupported_version' -Errors @('version_below_minimum_1_5_22')
        Write-QuotaOutput $res
        exit (Get-ExitCodeForStatus $res.status)
    }
    $uExit = if ($fx.PSObject.Properties['usage_exit_code']) { [int]$fx.usage_exit_code } else { 0 }
    $uOut = if ($fx.PSObject.Properties['usage_stdout']) {
        if ($fx.usage_stdout -is [string]) { $fx.usage_stdout } else { $fx.usage_stdout | ConvertTo-Json -Depth 10 -Compress }
    } else { '' }
    $uErr = if ($fx.PSObject.Properties['usage_stderr']) { [string]$fx.usage_stderr } else { '' }
    $uTimedOut = [bool]($fx.PSObject.Properties['usage_timeout'] -and $fx.usage_timeout)
    $res = Normalize-AgyUsagePayload -CliVersion $semver.ToString() -ExitCode $uExit -Stdout $uOut -Stderr $uErr -TimedOut $uTimedOut
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

# Resolve executable (explicit `-Executable` or `agy` on PATH).
$exePath = $null
if (-not [string]::IsNullOrWhiteSpace($Executable)) {
    if (Test-Path -LiteralPath $Executable) {
        $exePath = (Resolve-Path -LiteralPath $Executable).Path
    }
} else {
    $cmd = Get-Command 'agy' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $cmd) {
        $exePath = $cmd.Source
    }
}

if (-not $exePath) {
    $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'unknown' -Errors @('executable_not_found')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

# Step 1: Bounded read-only version check (`agy --version`).
$verRun = Invoke-BoundedProcess -FilePath $exePath -Arguments @('--version') -TimeoutSeconds $TimeoutSec
if (-not $verRun.Started) {
    $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'error' -Errors @('version_probe_spawn_failed')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}
if ($verRun.TimedOut) {
    $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'error' -Errors @('version_probe_timeout')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}
$semver = Parse-SemVer $verRun.Stdout
if ($null -eq $semver) {
    $res = New-QuotaResult -ProviderName 'agy' -Source 'agy --version' -Status 'unknown' -Errors @('version_unparseable')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}
if ($semver -lt $MIN_AGY_VERSION) {
    $res = New-QuotaResult -ProviderName 'agy' -CliVersion $semver.ToString() -Source 'agy --version' `
        -Status 'unsupported_version' -Errors @('version_below_minimum_1_5_22')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

# Step 2: Bounded read-only usage check (`agy usage --json`), zero model calls.
$usageRun = Invoke-BoundedProcess -FilePath $exePath -Arguments @('usage', '--json') -TimeoutSeconds $TimeoutSec
if (-not $usageRun.Started) {
    $res = New-QuotaResult -ProviderName 'agy' -CliVersion $semver.ToString() -Source 'agy usage --json' `
        -Status 'error' -Errors @('usage_probe_spawn_failed')
    Write-QuotaOutput $res
    exit (Get-ExitCodeForStatus $res.status)
}

$res = Normalize-AgyUsagePayload -CliVersion $semver.ToString() -ExitCode $usageRun.ExitCode `
    -Stdout $usageRun.Stdout -Stderr $usageRun.Stderr -TimedOut $usageRun.TimedOut
Write-QuotaOutput $res
exit (Get-ExitCodeForStatus $res.status)
