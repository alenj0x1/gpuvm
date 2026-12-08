#Requires -Version 7.3
<#
.SYNOPSIS
Builds and installs this checkout's GpuVM (scripts/dev-install.ps1), gently, and records which commit the installed
files came from, so the real layer can refuse to record a pass for an app that isn't HEAD's.

.DESCRIPTION
The build runs at idle priority with -Jobs cargo jobs (default 4), so the PC stays usable. Refuses when the app's
sources have uncommitted changes: the record names a commit, and the build must be that commit. The record
(tests/real/.installed.json, not committed) holds the commit, the git tree ids of every source path the installer is
built from, and the hashes of the installed programs, read after the install.

.EXAMPLE
pwsh -File tests/real/install.ps1
#>
param([int]$Jobs = 4, [switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'Real.psm1') -Force -DisableNameChecking
$repo = Get-RepoRoot

$dirty = @(git -C $repo status --porcelain -- (Get-AppSourcePaths) | Where-Object { $_ })
if ($dirty.Count) { throw "The app's sources have uncommitted changes; commit them first:`n$($dirty -join "`n")" }
$commit = (git -C $repo rev-parse HEAD).Trim()
$sources = Get-AppSourceIds 'HEAD'

if (-not $SkipBuild) {
    $env:CARGO_BUILD_JOBS = "$Jobs"
    $log = Join-Path ([IO.Path]::GetTempPath()) "gpuvm-real-install-$(Get-Date -Format yyyyMMdd-HHmmss).log"
    Write-Host "Building and installing $($commit.Substring(0, 8)) at idle priority, $Jobs jobs (log: $log)"
    $sw = [Diagnostics.Stopwatch]::StartNew()
    # `start /low` gives the build idle priority, which every compiler it starts inherits.
    $cmd = "start `"gpuvm-build`" /low /b /wait pwsh -NoProfile -File `"$(Join-Path $repo 'scripts\dev-install.ps1')`" > `"$log`" 2>&1"
    $p = Start-Process cmd.exe -ArgumentList '/d', '/c', $cmd -WindowStyle Hidden -PassThru -Wait
    Get-Content -LiteralPath $log -Tail 5 | ForEach-Object { "  $_" }
    if ($p.ExitCode) { throw "dev-install failed (exit $($p.ExitCode)); see $log" }
    Write-Host ("Built and installed in {0:N0} min" -f $sw.Elapsed.TotalMinutes)
}

$built = Join-Path $repo 'app\src-tauri\target\fast\gpuvm.exe'
$installed = Get-InstalledHashes
# The installer's copy differs from the build only in Tauri's bundle-type marker (NSS instead of UNK).
if ((Get-NormalizedExeHash $built) -ne (Get-NormalizedExeHash (Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'))) { throw "The installed gpuvm.exe isn't this build's ($built)." }
$hostBuilt = (Get-FileHash -LiteralPath (Join-Path $repo 'app\host\target\release\gpuvm-host.exe')).Hash
if ($installed.'gpuvm-host.exe' -ne $hostBuilt) { throw "The installed gpuvm-host.exe isn't this build's." }
$consoleBuilt = (Get-FileHash -LiteralPath (Join-Path $repo 'app\host\target\release\gpuvm-console.exe')).Hash
if ($installed.'gpuvm.com' -ne $consoleBuilt) { throw "The installed gpuvm.com isn't this build's." }

[ordered]@{
    commit = $commit
    sources = $sources
    files = $installed
    at = (Get-Date).ToUniversalTime().ToString('o')
} | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 -LiteralPath (Join-Path $PSScriptRoot '.installed.json')
Write-Host "Recorded: the installed GpuVM is $($commit.Substring(0, 8))."
