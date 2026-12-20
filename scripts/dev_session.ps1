#Requires -Version 5.1
<#
.SYNOPSIS
  O1.1 — stage one new disposable dev session under state/dev/ (stage only).

  Copies debug binaries, or release binaries with -Release, beside a new session
  folder. Does not reset, enumerate processes, parse discovery, or modify an
  existing session.
#>
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[a-z0-9][a-z0-9_-]{0,62}$')]
    [string] $Session,

    [string] $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path,

    [switch] $Release
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-RepoRoot {
    param([string] $Root)
    foreach ($marker in @('Cargo.toml', 'STACK.md', 'scripts/dev_session.ps1')) {
        $path = Join-Path $Root $marker
        if (-not (Test-Path -LiteralPath $path)) {
            throw "Not an Apollo repository root (missing $marker): $Root"
        }
    }
}

function Deny-ReparseAncestor {
    param([string] $Leaf)
    $path = [System.IO.Path]::GetFullPath($Leaf)
    while ($true) {
        if (-not (Test-Path -LiteralPath $path)) {
            $parent = Split-Path -Parent $path
            if (-not $parent -or $parent -eq $path) { break }
            $path = $parent
            continue
        }
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unsafe ancestor reparse point: $($item.FullName)"
        }
        $parent = $item.Parent
        if (-not $parent) { break }
        $path = $parent.FullName
    }
}

function Get-DevRoot {
    param([string] $Root)
    $dev = Join-Path $Root 'state/dev'
    Deny-ReparseAncestor -Leaf $dev
    if (-not (Test-Path -LiteralPath $dev)) {
        New-Item -ItemType Directory -Path $dev | Out-Null
    }
    $item = Get-Item -LiteralPath $dev -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'state/dev is a reparse point; refusing.'
    }
    return $item.FullName
}

function Resolve-SessionDir {
    param([string] $DevRoot, [string] $Name)
    $candidate = Join-Path $DevRoot $Name
    $full = [System.IO.Path]::GetFullPath($candidate)
    $devFull = [System.IO.Path]::GetFullPath($DevRoot)
    $prefix = $devFull.TrimEnd('\') + '\'
    if (-not $full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Session path escapes state/dev: $full"
    }
    if (Test-Path -LiteralPath $full) {
        throw "Session '$Name' already exists; choose a fresh name (no restaging)."
    }
    Deny-ReparseAncestor -Leaf $full
    return $full
}

Assert-RepoRoot -Root $RepoRoot
$devRoot = Get-DevRoot -Root $RepoRoot
$sessionDir = Resolve-SessionDir -DevRoot $devRoot -Name $Session
$dataRoot = Join-Path $sessionDir 'data'
$build = if ($Release) { 'release' } else { 'debug' }
$cli = Join-Path $RepoRoot "target/$build/apollo.exe"
$desktop = Join-Path $RepoRoot "target/$build/apollo-desktop.exe"

foreach ($src in @($cli, $desktop)) {
    if (-not (Test-Path -LiteralPath $src)) {
        throw "Missing build output: $src (run cargo build -p apollo-cli -p apollo-desktop --locked, with --release for -Release)"
    }
}

function Grant-NewSessionDirAcl {
    param([string] $Dir)
    if ($env:OS -ne 'Windows_NT') { return }
    $account = "$env:USERDOMAIN\$env:USERNAME"
    $out = & icacls $Dir /inheritance:r /grant:r "${account}:(OI)(CI)F" 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "icacls on new session directory failed: $out"
    }
}

New-Item -ItemType Directory -Path $sessionDir | Out-Null
Grant-NewSessionDirAcl -Dir $sessionDir
New-Item -ItemType Directory -Path (Join-Path $sessionDir 'inputs') | Out-Null
New-Item -ItemType Directory -Path (Join-Path $sessionDir 'captures') | Out-Null
# `data/` is created by the runner on first serve or Desktop launch (bootstrap contract).

Copy-Item -LiteralPath $cli -Destination (Join-Path $sessionDir 'apollo.exe')
Copy-Item -LiteralPath $desktop -Destination (Join-Path $sessionDir 'apollo-desktop.exe')

@{
    session = $sessionDir
    data    = $dataRoot
    apollo  = Join-Path $sessionDir 'apollo.exe'
    desktop = Join-Path $sessionDir 'apollo-desktop.exe'
    build   = $build
} | ConvertTo-Json -Compress