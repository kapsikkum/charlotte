#Requires -Version 5.1
<#
.SYNOPSIS
  Build the portable Windows artifacts for Charlotte from an existing exe.

.DESCRIPTION
  Stages charlotte-<version>-windows-x86_64\ with the binary, bundled modules,
  a comment-only config.toml seed, README.txt and VERSION, then writes a zip
  and a SHA256 checksum file under -Out. Nothing is installed and nothing is
  downloaded; only PowerShell 5.1+ cmdlets are used.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File packaging\windows\portable.ps1 `
    -Bin target\release\charlotte.exe -Out dist -Version 0.1.0
#>
[CmdletBinding()]
param(
    [string]$Bin = "target\release\charlotte.exe",
    [string]$Out = "dist",
    [string]$Version = "0.1.0",
    [switch]$IncludeMock
)

$ErrorActionPreference = "Stop"

function Resolve-RepoPath([string]$Path) {
    if ([System.IO.Path]::IsPathRooted($Path)) { return $Path }
    return (Join-Path $script:RepoRoot $Path)
}

if ($Version -notmatch '^[0-9A-Za-z._-]+$') {
    throw "invalid version: '$Version'"
}

$script:RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$Bin = Resolve-RepoPath $Bin
$Out = Resolve-RepoPath $Out
$Modules = Join-Path $script:RepoRoot "modules"

if (-not (Test-Path -LiteralPath $Bin -PathType Leaf)) {
    throw "binary not found: $Bin (build it first or pass -Bin)"
}
if (-not (Test-Path -LiteralPath $Modules -PathType Container)) {
    throw "modules directory not found: $Modules"
}

$Name = "charlotte-$Version-windows-x86_64"
$Stage = Join-Path $Out $Name
$Zip = Join-Path $Out "$Name.zip"
$Sums = Join-Path $Out "sha256sums.txt"

New-Item -ItemType Directory -Force -Path $Out | Out-Null

# Idempotent: rebuild the stage and the named artifacts from scratch.
if (Test-Path -LiteralPath $Stage) {
    Remove-Item -LiteralPath $Stage -Recurse -Force
}
if (Test-Path -LiteralPath $Zip) { Remove-Item -LiteralPath $Zip -Force }
if (Test-Path -LiteralPath $Sums) { Remove-Item -LiteralPath $Sums -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "modules") | Out-Null

Copy-Item -LiteralPath $Bin -Destination (Join-Path $Stage "charlotte.exe")

# Bundle only real modules: a directory counts only when it has module.toml.
# modules\mock is the test fixture and never ships unless -IncludeMock.
$Candidates = @(Get-ChildItem -LiteralPath $Modules -Directory | Where-Object {
        Test-Path -LiteralPath (Join-Path $_.FullName "module.toml") -PathType Leaf
    })
$Found = 0
foreach ($Dir in $Candidates) {
    if ($Dir.Name -eq "mock" -and -not $IncludeMock) {
        Write-Output "skip: modules\mock (developer module; pass -IncludeMock to bundle)"
        continue
    }
    Copy-Item -LiteralPath $Dir.FullName -Destination (Join-Path $Stage "modules") -Recurse
    if ($Dir.Name -ne "mock") { $Found++ }
}
if (-not $IncludeMock -and (Test-Path -LiteralPath (Join-Path $Stage "modules\mock"))) {
    throw "modules\mock was staged without -IncludeMock"
}
if ($Found -eq 0) {
    Write-Warning "no modules bundled"
}

$ConfigSeed = @'
# Charlotte configuration seed.
#
# The portable build does not read this file from the package directory.
# Copy it to %APPDATA%\charlotte\config.toml to start from a clean file, or
# point CHARLOTTE_CONFIG_DIR at the directory that contains it.
#
# Schema lives in docs/CONFIG.md. Charlotte writes its own defaults on first
# run, so an empty file is also valid.
#
# schema = 1
#
# [app]
# start_minimized = true
# close_to_tray = true
'@
[System.IO.File]::WriteAllText(
    (Join-Path $Stage "config.toml"),
    ($ConfigSeed -replace "`r`n", "`n").TrimEnd() + "`n",
    (New-Object System.Text.UTF8Encoding($false))
)

$Readme = @"
Charlotte $Version (Windows x86_64, portable)

This folder is self-contained. Nothing is installed and no registry entry is
required.

Run:

    charlotte.exe

Modules are bundled in modules\ next to the exe; Charlotte also reads
%LOCALAPPDATA%\charlotte\modules. Later paths win when module ids collide.

Configuration: %APPDATA%\charlotte\config.toml
Data:          %LOCALAPPDATA%\charlotte
Cache:         %LOCALAPPDATA%\charlotte\cache
State:         %LOCALAPPDATA%\charlotte\state
User modules:  %LOCALAPPDATA%\charlotte\modules

config.toml in this folder is a commented seed, not the live file.

HID access needs no administrator rights. Optional autostart is set by
Charlotte itself under HKCU\Software\Microsoft\Windows\CurrentVersion\Run.

Verify the download with:

    Get-FileHash -Algorithm SHA256 charlotte-$Version-windows-x86_64.zip

and compare it with sha256sums.txt. Details: docs/PACKAGING.md.
"@
[System.IO.File]::WriteAllText(
    (Join-Path $Stage "README.txt"),
    ($Readme -replace "`r`n", "`n").TrimEnd() + "`n",
    (New-Object System.Text.UTF8Encoding($false))
)
[System.IO.File]::WriteAllText(
    (Join-Path $Stage "VERSION"),
    "$Version`n",
    (New-Object System.Text.UTF8Encoding($false))
)

Compress-Archive -Path $Stage -DestinationPath $Zip -CompressionLevel Optimal

$Hash = (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText(
    $Sums,
    "$Hash  ${Name}.zip`n",
    (New-Object System.Text.ASCIIEncoding)
)

Write-Output "stage:    $Stage"
Write-Output "artifact: $Zip"
Write-Output "artifact: $Sums"
