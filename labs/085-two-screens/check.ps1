#Requires -Version 7.3
<#
.SYNOPSIS
Lab 085: a machine already set to two screens, opened as the person has it (no setting is changed): the main screen
on the main monitor (the desktop icons there), two different pictures, again after reopening, and
Ctrl+Alt+Shift+Q from either window closing both. Reports each viewer's frame rate.
.EXAMPLE
pwsh -File labs/085-two-screens/check.ps1 -Vm win11 -Rounds 2
#>
param([Parameter(Mandatory)][string]$Vm, [int]$Rounds = 2)
$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
. (Join-Path $repo 'tests\e2e\suites\40-person-viewer.ps1')
Start-E2ERun (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-lab085-check-$(Get-Date -Format yyyyMMdd-HHmmss)")
if (-not ('Lab085C' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Lab085C {
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  static void K(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(40); }
  public static void Quit() { K(0x11, false); K(0x12, false); K(0x10, false); K(0x51, false); K(0x51, true); K(0x10, true); K(0x12, true); K(0x11, true); }
}
'@
}
Add-Type -AssemblyName System.Windows.Forms
$sandbox = (Get-Content (Join-Path $env:LOCALAPPDATA 'GpuVM\viewer-sandboxes.json') | ConvertFrom-Json).$Vm
$data = Join-Path $env:LOCALAPPDATA "Packages\$($sandbox.ToLower())\AC\Viewer"

function Get-Viewers {
    foreach ($p in @(Get-Process GpuVMViewer -ErrorAction SilentlyContinue)) {
        foreach ($h in [E2E]::WindowsOf([uint32]$p.Id)) {
            $r = [E2E]::Rect($h)
            if ($r[2] -lt 400) { continue }
            [pscustomobject]@{ Pid = $p.Id; X = $r[0]; Y = $r[1]; W = $r[2]; H = $r[3]; Primary = [Windows.Forms.Screen]::FromHandle($h).Primary }
        }
    }
}
# How busy a corner is: desktop icons make it busy, the smooth wallpaper doesn't.
function Busy([int]$X, [int]$Y) {
    $b = Bytes (Grab $X $Y 90 200); $n = 0
    for ($i = 4; $i + 2 -lt $b.Length; $i += 4) { if ([Math]::Abs($b[$i] - $b[$i - 4]) + [Math]::Abs($b[$i + 1] - $b[$i - 3]) -gt 40) { $n++ } }
    $n
}
function Rates {
    foreach ($dir in @((Join-Path $data 'logs'), (Join-Path $data 'Screen2\logs'))) {
        $log = Get-ChildItem $dir -Filter 'Moonlight-*.log' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
        if (-not $log) { continue }
        $t = Get-Content $log.FullName -Raw
        $fps = [regex]::Match($t, 'Incoming frame rate from network: ([\d.]+)').Groups[1].Value
        $drop = [regex]::Match($t, 'Frames dropped by your network connection: ([\d.]+)').Groups[1].Value
        $dec = [regex]::Match($t, 'Average decoding time: ([\d.]+)').Groups[1].Value
        "$(Split-Path (Split-Path $dir) -Leaf): $fps FPS, $drop% dropped, $dec ms decoding"
    }
}

for ($round = 1; $round -le $Rounds; $round++) {
    Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep -Seconds 3
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $null = Open-PvFromApp "round $round" $Vm 400
    $two = @(Wait-For { $w = @(Get-Viewers); if ($w.Count -ge 2) { $w } } 60)
    Check "round ${round}: two windows" ($two.Count -eq 2) "$($two.Count), opened in $([int]$sw.Elapsed.TotalSeconds) s"
    if ($two.Count -ne 2) { continue }
    Start-Sleep -Seconds 4
    $main = $two | Where-Object Primary | Select-Object -First 1
    $side = $two | Where-Object { -not $_.Primary } | Select-Object -First 1
    [E2E]::Move($main.X + 960, $main.Y + 700); Start-Sleep -Seconds 2
    $bm = Busy ($main.X + 4) ($main.Y + 4); $bs = Busy ($side.X + 4) ($side.Y + 4)
    Shot "round-$round-main"
    Check "round ${round}: the desktop icons are on the main monitor" ($bm -gt 3 * [Math]::Max($bs, 20)) "main corner $bm, second corner $bs"
    Start-Sleep -Seconds 20
    # Ctrl+Alt+Shift+Q from the second window (round 1) or the main one (round 2).
    $from = if ($round % 2) { $side } else { $main }
    [E2E]::Click($from.X + 960, $from.Y + 500); Start-Sleep -Milliseconds 600
    [Lab085C]::Quit()
    $gone = Wait-For { -not (Get-Process GpuVMViewer -ErrorAction SilentlyContinue) } 15
    Check "round ${round}: Ctrl+Alt+Shift+Q from the $(if ($round % 2) { 'second' } else { 'main' }) window closes both" ([bool]$gone) "$(@(Get-Process GpuVMViewer -ErrorAction SilentlyContinue).Count) left"
    $rates = @(Rates)
    foreach ($line in $rates) { Write-Host "     $line" }
    $second = [double]([regex]::Match(($rates | Where-Object { $_ -like 'Screen2*' }), '([\d.]+) FPS').Groups[1].Value)
    $hz = (@(Invoke-GpuVMCli Get-GpuVMMonitor) | Where-Object { -not $_.primary } | Select-Object -First 1).hz
    Check "round ${round}: the second screen streams at its monitor's rate" ($second -gt 0 -and $second -le $hz + 3) "$second FPS for a $hz Hz monitor"
}
Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Stop-Process -Force
