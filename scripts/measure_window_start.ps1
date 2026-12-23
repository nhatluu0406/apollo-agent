# D2.12: time the production window and sample its memory. Starts only the pair it is given, in
# disposable bundles under -WorkRoot, and stops only the runners left from those bundles, by id.
param(
    [Parameter(Mandatory = $true)] [string] $DesktopExe,
    [Parameter(Mandatory = $true)] [string] $RunnerExe,
    [Parameter(Mandatory = $true)] [string] $WorkRoot,
    [Parameter(Mandatory = $true)] [string] $OutFile,
    [int] $FreshRuns = 3,
    [int] $SettleSeconds = 8,
    # Test hook: throw at the start of this launch (1-based), to show the cleanup path.
    [int] $FaultAtLaunch = 0
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-Tree([int] $rootId) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($rootId)
    $grew = $true
    while ($grew) {
        $grew = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId) -and -not $ids.Contains([int]$p.ProcessId)) {
                [void]$ids.Add([int]$p.ProcessId); $grew = $true
            }
        }
    }
    return @($all | Where-Object { $ids.Contains([int]$_.ProcessId) })
}

function Measure-Memory($tree) {
    $rows = foreach ($p in $tree) {
        $proc = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
        if ($proc) { [pscustomobject]@{ name = $p.Name; ws_mb = [math]::Round($proc.WorkingSet64 / 1MB, 1); private_mb = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1) } }
    }
    $rows = @($rows)
    $groups = [ordered]@{}
    foreach ($g in ($rows | Group-Object name)) {
        $groups[$g.Name] = [ordered]@{
            count = $g.Count
            working_set_mb = [math]::Round(($g.Group | Measure-Object ws_mb -Sum).Sum, 1)
            private_mb = [math]::Round(($g.Group | Measure-Object private_mb -Sum).Sum, 1)
        }
    }
    return [ordered]@{
        processes = $rows.Count
        working_set_mb_total = [math]::Round(($rows | Measure-Object ws_mb -Sum).Sum, 1)
        private_mb_total = [math]::Round(($rows | Measure-Object private_mb -Sum).Sum, 1)
        by_name = $groups
    }
}

$invocationStart = [DateTime]::UtcNow.AddSeconds(-1)
# Runner processes proven to belong to this invocation: seen in the tree of a Desktop this script
# started. The Desktop leaves its runner running, so the tree is the only proof of who started it.
$owned = [System.Collections.Generic.Dictionary[int, string]]::new()
$launches = 0

function Add-OwnedRunners([int] $rootId) {
    foreach ($p in (Get-Tree $rootId)) {
        if ($p.Name -ieq 'apollo-runner.exe' -and -not $owned.ContainsKey([int]$p.ProcessId)) {
            $owned[[int]$p.ProcessId] = 'seen in the tree of a Desktop this script started'
        }
    }
}

# Stops each owned runner that is still the same process: same id, name and path under the work
# root, and created after this invocation began. Never throws, so it cannot hide the first error.
function Stop-OwnedRunners([string] $root) {
    $stopped = 0
    try {
        $prefix = [System.IO.Path]::GetFullPath($root).TrimEnd('\', '/') + '\'
        foreach ($id in @($owned.Keys)) {
            $p = Get-CimInstance Win32_Process -Filter "ProcessId = $id" -ErrorAction SilentlyContinue
            if ($p -and $p.Name -ieq 'apollo-runner.exe' -and $p.ExecutablePath -and
                $p.ExecutablePath.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase) -and
                $p.CreationDate.ToUniversalTime() -ge $invocationStart) {
                Stop-Process -Id $id -Confirm:$false -ErrorAction SilentlyContinue
                $stopped++
            }
        }
    } catch { }
    return $stopped
}

function Invoke-Launch([string] $bundle, [string] $label) {
    $info = New-Object System.Diagnostics.ProcessStartInfo (Join-Path $bundle 'apollo.exe')
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.WorkingDirectory = $env:SystemRoot
    foreach ($k in @($info.EnvironmentVariables.Keys)) { if ($k -like 'WEBVIEW2_*') { $info.EnvironmentVariables.Remove($k) } }
    $script:launches++
    if ($FaultAtLaunch -eq $script:launches) { throw "injected fault at launch $FaultAtLaunch" }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = [System.Diagnostics.Process]::Start($info)
    $record = [ordered]@{ label = $label; pid_recorded = $false }
    try {
        $line = $proc.StandardOutput.ReadLineAsync()
        if (-not $line.Wait(60000)) { throw 'no ready line in 60 s' }
        $record.ready_line_ms = $sw.ElapsedMilliseconds
        $ready = $line.Result | ConvertFrom-Json
        $record.window_state = $ready.window
        $record.attach_state = $ready.attach.state
        $record.webview2_version = $ready.webview2.version
        $handle = 0
        while ($handle -eq 0 -and $sw.ElapsedMilliseconds -lt 60000) {
            $proc.Refresh(); $handle = [int64]$proc.MainWindowHandle
            if ($handle -eq 0) { Start-Sleep -Milliseconds 20 }
        }
        $record.main_window_ms = $sw.ElapsedMilliseconds
        Start-Sleep -Seconds $SettleSeconds
        $tree = Get-Tree $proc.Id
        $record.memory_after_settle = Measure-Memory $tree
        $record.tree_names = @($tree | ForEach-Object { $_.Name } | Sort-Object -Unique)
        $record.runner_present = [bool]($tree | Where-Object { $_.Name -ieq 'apollo-runner.exe' })
    } finally {
        # Nothing here may throw: the original error stays the one the caller sees.
        try {
            Add-OwnedRunners $proc.Id
            $proc.Refresh()
            $swExit = [System.Diagnostics.Stopwatch]::StartNew()
            if (-not $proc.HasExited) {
                [void]$proc.CloseMainWindow()
                if (-not $proc.WaitForExit(20000)) { Stop-Process -Id $proc.Id -Force -Confirm:$false; $record.forced_stop = $true }
            }
            $record.exit_ms = $swExit.ElapsedMilliseconds
            $record.exit_code = if ($proc.HasExited) { $proc.ExitCode } else { $null }
        } catch { $record.cleanup_error = $_.Exception.Message }
    }
    return $record
}

$runs = @()
$sha = { param($p) (Get-FileHash -Algorithm SHA256 -LiteralPath $p).Hash.ToLowerInvariant() }
$stoppedRunners = 0
try {
    for ($i = 1; $i -le $FreshRuns; $i++) {
        $bundle = Join-Path $WorkRoot "fresh-$i\apollo-v1.0.0"
        New-Item -ItemType Directory -Force -Path $bundle | Out-Null
        Copy-Item -LiteralPath $DesktopExe -Destination (Join-Path $bundle 'apollo.exe')
        Copy-Item -LiteralPath $RunnerExe -Destination (Join-Path $bundle 'apollo-runner.exe')
        $runs += Invoke-Launch $bundle "fresh-profile-$i"
    }
    # Second launch on the first run's now-populated profile.
    $runs += Invoke-Launch (Join-Path $WorkRoot 'fresh-1\apollo-v1.0.0') 'second-launch-existing-profile'
} finally {
    # Runs also when a launch failed. The Desktop leaves its runner running by design.
    $stoppedRunners = Stop-OwnedRunners $WorkRoot
}
$result = [ordered]@{
    runners_left_and_stopped = $stoppedRunners
    desktop_sha256 = (& $sha $DesktopExe)
    runner_sha256 = (& $sha $RunnerExe)
    build_profile = 'cargo dev (unoptimized + debuginfo), the profile of the local preview'
    fresh_runs = $FreshRuns
    settle_seconds = $SettleSeconds
    runs = $runs
}
$result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutFile -Encoding utf8
Write-Host "wrote $OutFile"
