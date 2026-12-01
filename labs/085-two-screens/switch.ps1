#Requires -Version 7.3
<#
.SYNOPSIS
Lab 085: switching a machine from one screen to two, several times, watching the main viewer's log for a stream that
waits for a full frame (IDR) and never gets one, and whether moving the pointer over the picture brings it back.
.EXAMPLE
pwsh -File labs/085-two-screens/switch.ps1 -Vm lab-dual -Rounds 3
#>
param([Parameter(Mandatory)][string]$Vm, [int]$Rounds = 3)
$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
. (Join-Path $repo 'tests\e2e\suites\40-person-viewer.ps1')
Start-E2ERun (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-lab085-switch-$(Get-Date -Format yyyyMMdd-HHmmss)")
$sandbox = (Get-Content (Join-Path $env:LOCALAPPDATA 'GpuVM\viewer-sandboxes.json') | ConvertFrom-Json).$Vm
$logs = Join-Path $env:LOCALAPPDATA "Packages\$($sandbox.ToLower())\AC\Viewer\logs"
$other = @(Invoke-GpuVMCli Get-GpuVMMonitor) | Where-Object { -not $_.primary } | Select-Object -First 1

function Close-Viewers { Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep -Seconds 3 }
function Last-Log { Get-ChildItem $logs -Filter 'Moonlight-*.log' | Sort-Object LastWriteTime | Select-Object -Last 1 }
function Waiting($Log) {
    $lines = @(Get-Content $Log.FullName)
    $idr = ($lines | Select-String 'Waiting for IDR frame' | Select-Object -Last 1).LineNumber
    $after = if ($idr) { @($lines[$idr..($lines.Count - 1)] | Where-Object { $_ -match 'Recreating renderer|first frame|Received first|IDR frame received|decode' }) } else { @() }
    [pscustomobject]@{ Stuck = [bool]$idr; Lines = $lines.Count; After = $after.Count }
}

for ($round = 1; $round -le $Rounds; $round++) {
    Close-Viewers
    $null = Invoke-GpuVMCli Set-GpuVMStreamingClient @{ Name = $Vm; SecondMonitor = 'none' }
    $null = Open-PvFromApp "round $round, one screen" $Vm 300
    Close-Viewers
    $null = Invoke-GpuVMCli Set-GpuVMStreamingClient @{ Name = $Vm; SecondMonitor = $other.id }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $null = Open-PvFromApp "round $round, two screens" $Vm 300
    Start-Sleep -Seconds 20
    $log = Last-Log
    $a = Get-Content $log.FullName -Raw
    $frames1 = ([regex]::Matches($a, 'Waiting for IDR frame')).Count
    Shot "round-$round-still"
    [E2E]::Move(960, 540); Start-Sleep -Seconds 1
    $before = Bytes (Grab 760 340 400 400)
    $tx = 800 + $round * 70; $ty = 420 + $round * 50
    for ($i = 1; $i -le 10; $i++) { [E2E]::Move(960 + [int](($tx - 960) * $i / 10), 540 + [int](($ty - 540) * $i / 10)); Start-Sleep -Milliseconds 30 }
    Start-Sleep -Seconds 3
    $after = Bytes (Grab 760 340 400 400)
    $n = 0; for ($i = 0; $i + 2 -lt $before.Length; $i += 16) { if ([Math]::Abs($before[$i] - $after[$i]) + [Math]::Abs($before[$i + 1] - $after[$i + 1]) -gt 30) { $n++ } }
    $back = Get-Process GpuVMViewer -ErrorAction SilentlyContinue | ForEach-Object { [E2E]::WindowsOf([uint32]$_.Id) } | ForEach-Object { $r = [E2E]::Rect($_); if ($r[2] -gt 400) { [E2E]::ProcessNameAt($r[0] + [int]($r[2] / 2), $r[1] + [int]($r[3] / 2)) } }
    Check "round ${round}: both screens in front" (@($back | Where-Object { $_ -eq 'GpuVMViewer' }).Count -eq 2) ($back -join ', ')
    Check "round ${round}: the picture follows the pointer" ($n -gt 0) "$n changed samples, IDR waits in log: $frames1, log $($log.Name), opened in $([int]$sw.Elapsed.TotalSeconds) s"
}
Close-Viewers
$null = Invoke-GpuVMCli Set-GpuVMStreamingClient @{ Name = $Vm; SecondMonitor = 'none' }
