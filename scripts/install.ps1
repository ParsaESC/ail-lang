# AIL v1.0.0 Windows PowerShell Installer
# Mirrors `scripts/install.sh` cleanly using zero-cargo `ailc-rs/build.ps1`.
# Usage:
#   pwsh -File scripts/install.ps1 [-FromSource] [-VerifySha256 <SHA256SUMS>] [-InstallDir <dir>]
param(
    [switch]$FromSource,
    [string]$VerifySha256 = "",
    [string]$InstallDir = ""
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $ScriptDir

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    if (-not [string]::IsNullOrWhiteSpace($env:AIL_INSTALL_DIR)) {
        $InstallDir = $env:AIL_INSTALL_DIR
    } else {
        $InstallDir = Join-Path $env:LOCALAPPDATA "ail\bin"
    }
}
$ShareDir = if (-not [string]::IsNullOrWhiteSpace($env:AIL_HOME)) {
    $env:AIL_HOME
} else {
    Join-Path (Split-Path -Parent $InstallDir) "share"
}

if (-not [string]::IsNullOrWhiteSpace($VerifySha256)) {
    if (-not (Test-Path $VerifySha256)) {
        throw "Checksum file not found: $VerifySha256"
    }
    $BaseDir = Split-Path -Parent (Resolve-Path $VerifySha256)
    foreach ($line in Get-Content $VerifySha256) {
        $trimmed = $line.Trim()
        if ([string]::IsNullOrWhiteSpace($trimmed)) { continue }
        $parts = $trimmed -split "\s{2,}", 2
        if ($parts.Count -ne 2) { throw "Malformed SHA256SUMS line: $trimmed" }
        $expected = $parts[0].ToLowerInvariant()
        if ([System.IO.Path]::IsPathRooted($parts[1]) -or ($parts[1] -split '[\\/]' ) -contains '..') {
            throw "Unsafe path traversal in SHA256SUMS entry: $($parts[1])"
        }
        $target = Join-Path $BaseDir $parts[1]
        if (-not (Test-Path $target)) { throw "Missing checksum target: $target" }
        $actual = (Get-FileHash -Algorithm SHA256 -Path $target).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "SHA-256 mismatch for $($parts[1]): expected $expected, got $actual"
        }
    }
    Write-Host "SHA256SUMS verified OK."
}

$BinSrc = Join-Path $RepoRoot "ailc-rs\target\ailc-rs.exe"
if ($FromSource -or (-not (Test-Path $BinSrc))) {
    $BuildPs1 = Join-Path $RepoRoot "ailc-rs\build.ps1"
    & $BuildPs1
    if ($LASTEXITCODE -ne 0) {
        throw "ailc-rs/build.ps1 failed with exit code $LASTEXITCODE"
    }
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $ShareDir | Out-Null

Copy-Item -Force $BinSrc (Join-Path $InstallDir "ailc-rs.exe")
foreach ($dirName in @("runtime", "stdlib")) {
    $dst = Join-Path $ShareDir $dirName
    if (Test-Path $dst) { Remove-Item -Recurse -Force $dst }
    Copy-Item -Recurse -Force (Join-Path $RepoRoot $dirName) $dst
}
Copy-Item -Force (Join-Path $RepoRoot "AIL_SPEC_MINI.md") (Join-Path $ShareDir "AIL_SPEC_MINI.md")

Write-Host "Installed ailc-rs.exe -> $(Join-Path $InstallDir 'ailc-rs.exe')"
Write-Host "Installed runtime, stdlib & AIL_SPEC_MINI.md -> $ShareDir"
Write-Host "Set AIL_RUNTIME_DIR=$(Join-Path $ShareDir 'runtime') and add $InstallDir to your PATH."
