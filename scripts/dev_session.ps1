#Requires -Version 5.1
<#
.SYNOPSIS
  O1.1 — stage, validate and optionally reset one disposable dev session under state/dev/.

  Refuses reparse paths, paths outside the repo state/dev root, and reset while runner
  processes or unconfirmed shutdown may still own the session profile.
#>
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('stage', 'reset')]
    [string] $Action,

    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[a-z0-9][a-z0-9_-]{0,62}$')]
    [string] $Session,

    [string] $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-DevRoot {
    param([string] $Root)
    $dev = Join-Path $Root 'state/dev'
    New-Item -ItemType Directory -Force -Path $dev | Out-Null
    $item = Get-Item -LiteralPath $dev -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'state/dev is a reparse point; refusing.'
    }
    return $item.FullName
}

function Get-SessionDir {
    param([string] $DevRoot, [string] $Name)
    $candidate = Join-Path $DevRoot $Name
    $full = [System.IO.Path]::GetFullPath($candidate)
    $devFull = [System.IO.Path]::GetFullPath($DevRoot)
    if (-not $full.StartsWith($devFull.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw "Session path escapes state/dev: $full"
    }
    $item = Get-Item -LiteralPath $full -Force -ErrorAction SilentlyContinue
    if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Session path is a reparse point: $full"
    }
    return $full
}

function Deny-ReparseUnder {
    param([string] $Root)
    if (-not (Test-Path -LiteralPath $Root)) { return }
    $queue = [System.Collections.Queue]::new()
    $queue.Enqueue((Get-Item -LiteralPath $Root -Force))
    while ($queue.Count -gt 0) {
        $item = $queue.Dequeue()
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Reparse point under session tree: $($item.FullName)"
        }
        if ($item.PSIsContainer) {
            foreach ($child in Get-ChildItem -LiteralPath $item.FullName -Force) {
                $queue.Enqueue($child)
            }
        }
    }
}

function Get-SessionPrefix {
    param([string] $SessionDir)
    return ([System.IO.Path]::GetFullPath($SessionDir).TrimEnd('\') + '\')
}

function Get-ProcessesUnderSession {
    param([string] $SessionDir)
    $prefix = Get-SessionPrefix -SessionDir $SessionDir
    Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
        if (-not $_.ExecutablePath) { return $false }
        $full = [System.IO.Path]::GetFullPath($_.ExecutablePath)
        return $full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)
    }
}

New-Item -ItemType Directory -Force -Path (Join-Path $RepoRoot 'state/dev') | Out-Null
$devRoot = Get-DevRoot -Root $RepoRoot
$sessionDir = Get-SessionDir -DevRoot $devRoot -Name $Session
$dataRoot = Join-Path $sessionDir 'data'
$cli = Join-Path $RepoRoot 'target/debug/apollo.exe'
$desktop = Join-Path $RepoRoot 'target/debug/apollo-desktop.exe'

function Test-DiscoveryReadable {
    param([string] $Root)
    $endpoint = Join-Path $Root 'runtime/endpoint.json'
    if (-not (Test-Path -LiteralPath $endpoint)) { return $false }
    try {
        $raw = Get-Content -LiteralPath $endpoint -Raw -Encoding UTF8
        $null = $raw | ConvertFrom-Json
        return $true
    } catch {
        return $false
    }
}

function Get-RunnerForSession {
    param([string] $Root, [string] $StagedApollo)
    if (-not (Test-DiscoveryReadable -Root $Root)) { return @() }
    $endpoint = Join-Path $Root 'runtime/endpoint.json'
    try {
        $disc = Get-Content -LiteralPath $endpoint -Raw -Encoding UTF8 | ConvertFrom-Json
        $runnerPid = [int]$disc.pid
        $proc = Get-Process -Id $runnerPid -ErrorAction SilentlyContinue
        if (-not $proc) { return @() }
        $image = $proc.Path
        if ($image -and ($image -ne $StagedApollo)) {
            throw "Refusing reset: discovery pid $runnerPid is not the staged runner image."
        }
        return @($proc)
    } catch {
        if ($_.Exception.Message -like 'Refusing reset:*') { throw }
        return @()
    }
}

function Protect-SessionTree {
    param([string] $Dir)
    if ($env:OS -ne 'Windows_NT') { return }
    $account = "$env:USERDOMAIN\$env:USERNAME"
    & icacls $Dir /inheritance:r /grant:r "${account}:(OI)(CI)F" /T | Out-Null
}

switch ($Action) {
    'stage' {
        New-Item -ItemType Directory -Force -Path $sessionDir, $dataRoot,
            (Join-Path $sessionDir 'inputs'), (Join-Path $sessionDir 'captures') | Out-Null
        Protect-SessionTree -Dir $sessionDir
        Deny-ReparseUnder -Root $sessionDir
        foreach ($src in @($cli, $desktop)) {
            if (-not (Test-Path -LiteralPath $src)) {
                throw "Missing build output: $src (run cargo build -p apollo-cli -p apollo-desktop --locked)"
            }
        }
        Copy-Item -LiteralPath $cli -Destination (Join-Path $sessionDir 'apollo.exe') -Force
        Copy-Item -LiteralPath $desktop -Destination (Join-Path $sessionDir 'apollo-desktop.exe') -Force
        @{
            session = $sessionDir
            data    = $dataRoot
            apollo  = Join-Path $sessionDir 'apollo.exe'
            desktop = Join-Path $sessionDir 'apollo-desktop.exe'
        } | ConvertTo-Json -Compress
    }
    'reset' {
        if (-not (Test-Path -LiteralPath $sessionDir)) {
            Write-Output "skip: session directory absent"
            exit 0
        }
        Deny-ReparseUnder -Root $sessionDir
        $stagedCli = Join-Path $sessionDir 'apollo.exe'
        $endpoint = Join-Path $dataRoot 'runtime/endpoint.json'
        if ((Test-Path -LiteralPath $endpoint) -and -not (Test-DiscoveryReadable -Root $dataRoot)) {
            throw 'Refusing reset: discovery record is present but unreadable.'
        }

        $runners = @(Get-RunnerForSession -Root $dataRoot -StagedApollo $stagedCli)
        if ($runners.Count -gt 0) {
            throw 'Refusing reset: authenticated runner still alive for this session root.'
        }

        $live = @(Get-ProcessesUnderSession -SessionDir $sessionDir)
        if (-not (Test-DiscoveryReadable -Root $dataRoot)) {
            if ($live.Count -gt 0) {
                throw 'Refusing reset: session processes are still running without readable discovery.'
            }
        } else {
            $shut = & $stagedCli --data-dir $dataRoot shutdown 2>&1
            if ($LASTEXITCODE -ne 0) {
                throw "Refusing reset: shutdown failed or ambiguous (exit $LASTEXITCODE): $shut"
            }
            Start-Sleep -Seconds 1
            if (@(Get-RunnerForSession -Root $dataRoot -StagedApollo $stagedCli).Count -gt 0) {
                throw 'Refusing reset: runner still alive after shutdown.'
            }
            $live = @(Get-ProcessesUnderSession -SessionDir $sessionDir)
        }

        foreach ($proc in $live) {
            Stop-Process -Id $proc.ProcessId -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Seconds 1
        if (@(Get-ProcessesUnderSession -SessionDir $sessionDir).Count -gt 0) {
            throw 'Refusing reset: session processes did not exit after shutdown.'
        }

        $deadline = (Get-Date).AddSeconds(30)
        $removed = $false
        while ((Get-Date) -lt $deadline) {
            try {
                Remove-Item -LiteralPath $sessionDir -Recurse -Force -ErrorAction Stop
                $removed = $true
                break
            } catch {
                Start-Sleep -Milliseconds 500
            }
        }
        if (-not $removed) {
            throw "Could not remove session tree (WebView2 or another handle still open): $sessionDir"
        }
        Write-Output "removed $sessionDir"
    }
}