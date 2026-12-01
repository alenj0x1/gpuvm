#Requires -Version 7.3
<#
.SYNOPSIS
Lab 085: the pointer stays on the machine's picture with several monitors, and a machine with two screens.
.DESCRIPTION
On a person's machine (not for agents) and a PC with two monitors, through the installed app:
  1. One screen, free mouse, full screen: the PC's pointer can't leave the picture for the other monitor.
  2. Two screens: two viewer windows, one full screen on each monitor, both with a picture; the pointer crosses to the
     second one and a right-click there opens the machine's menu on its second screen; closing the main window closes
     both.
Nobody should use the mouse or keyboard while it runs.
.EXAMPLE
pwsh -File labs/085-two-screens/run.ps1 -Vm lab-dual
#>
param([Parameter(Mandatory)][string]$Vm, [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-lab085-$(Get-Date -Format yyyyMMdd-HHmmss)"))
$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
. (Join-Path $repo 'tests\e2e\suites\40-person-viewer.ps1')
Start-E2ERun $Out
if (-not ('Lab085' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Lab085 {
  [StructLayout(LayoutKind.Sequential)] public struct P { public int X, Y; }
  [DllImport("user32.dll")] static extern bool GetCursorPos(out P p);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  public static int[] Cursor() { P p; GetCursorPos(out p); return new[] { p.X, p.Y }; }
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  public static void Escape() { keybd_event(0x1B, 1, 0, IntPtr.Zero); System.Threading.Thread.Sleep(40); keybd_event(0x1B, 1, 2, IntPtr.Zero); }
  public static void RightClick() { mouse_event(8, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(60); mouse_event(16, 0, 0, 0, IntPtr.Zero); }
}
'@
}
Add-Type -AssemblyName System.Windows.Forms
$log = Join-Path $env:LOCALAPPDATA 'GpuVM\app.log'
$logFrom = if (Test-Path $log) { (Get-Item $log).Length } else { 0 }
$screens = [Windows.Forms.Screen]::AllScreens
if ($screens.Count -lt 2) { throw 'This lab needs a PC with two monitors.' }

function Get-Viewers {
    foreach ($p in @(Get-Process GpuVMViewer -ErrorAction SilentlyContinue)) {
        foreach ($h in [E2E]::WindowsOf([uint32]$p.Id)) {
            $r = [E2E]::Rect($h)
            if ($r[2] -lt 400 -or $r[3] -lt 300) { continue }
            [pscustomobject]@{ Pid = $p.Id; Handle = $h; X = $r[0]; Y = $r[1]; W = $r[2]; H = $r[3]; Screen = [Windows.Forms.Screen]::FromHandle($h) }
        }
    }
}

function Close-Viewers {
    Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Stop-Process -Force
    $null = Wait-For { -not (Get-Process GpuVMViewer -ErrorAction SilentlyContinue) } 10
    Start-Sleep -Seconds 2
}

function Test-Picture($V) {
    $black = [E2E]::Black($V.X + [int]($V.W / 2) - 100, $V.Y + [int]($V.H / 2) - 60, 200, 120)
    $black -lt 200 * 120 * 0.9
}

function Grab-Region([int]$X, [int]$Y, [int]$W, [int]$H) { Bytes (Grab $X $Y $W $H) }

function Changed([byte[]]$A, [byte[]]$B) {
    $n = 0
    for ($i = 0; $i + 2 -lt [Math]::Min($A.Length, $B.Length); $i += 16) {
        $d = [Math]::Abs($A[$i] - $B[$i]) + [Math]::Abs($A[$i + 1] - $B[$i + 1]) + [Math]::Abs($A[$i + 2] - $B[$i + 2])
        if ($d -gt 60) { $n++ }
    }
    $n / ($A.Length / 16)
}

function Set-Client([hashtable]$Arguments) { $null = Invoke-GpuVMCli Set-GpuVMStreamingClient (@{ Name = $Vm } + $Arguments) }

try {
    Close-Viewers

    Set-E2ESuite 'one screen'
    Set-Client @{ SecondMonitor = 'none'; Monitor = 'primary'; Mouse = 'absolute'; DisplayMode = 'fullscreen' }
    $opened = Open-PvFromApp 'one screen' $Vm 300
    if ($opened) {
        $v = @(Get-Viewers) | Select-Object -First 1
        Check 'one screen: a single viewer window' (@(Get-Viewers).Count -eq 1) "$(@(Get-Viewers).Count) windows"
        Check 'one screen: the picture fills its monitor' (Test-PvFull $v) "$($v.X),$($v.Y) $($v.W)x$($v.H)"
        [E2E]::Click($v.X + [int]($v.W / 2), $v.Y + [int]($v.H / 2))
        Start-Sleep -Milliseconds 800
        $other = $screens | Where-Object { $_.DeviceName -ne $v.Screen.DeviceName } | Select-Object -First 1
        [E2E]::Move($other.Bounds.X + [int]($other.Bounds.Width / 2), $other.Bounds.Y + [int]($other.Bounds.Height / 2))
        Start-Sleep -Milliseconds 300
        $c = [Lab085]::Cursor()
        $inside = $c[0] -ge $v.X -and $c[0] -lt $v.X + $v.W -and $c[1] -ge $v.Y -and $c[1] -lt $v.Y + $v.H
        Check "one screen: the PC's pointer stays on the machine's picture" $inside "pointer at $($c[0]),$($c[1])"
        Shot 'one-screen'
        $mx = $v.X + [int]($v.W / 2); $my = $v.Y + [int]($v.H / 2)
        [E2E]::Move($mx, $my)
        Start-Sleep -Milliseconds 500
        $before = Grab-Region ($mx - 10) ($my - 10) 360 420
        [Lab085]::RightClick()
        Start-Sleep -Milliseconds 1500
        $after = Grab-Region ($mx - 10) ($my - 10) 360 420
        $share = Changed $before $after
        Shot 'one-screen-menu'
        Check "one screen: a right-click opens the machine's menu" ($share -gt 0.15) ("{0:P0} of the area changed" -f $share)
        [Lab085]::Escape()
    }
    Close-Viewers

    Set-E2ESuite 'two screens'
    $other = @(Invoke-GpuVMCli Get-GpuVMMonitor) | Where-Object { -not $_.primary } | Select-Object -First 1
    Set-Client @{ SecondMonitor = $other.id }
    # Another program's window on the second monitor: the second screen must still come out in front of it.
    $blocker = Start-Process notepad -PassThru
    $null = Wait-For { $blocker.Refresh(); $blocker.MainWindowHandle -ne 0 } 10
    $null = [Lab085]::MoveWindow($blocker.MainWindowHandle, $other.x + 200, $other.y + 150, 1200, 760, $true)
    $opened = Open-PvFromApp 'two screens' $Vm 600
    if ($opened) {
        $two = Wait-For { $w = @(Get-Viewers); if ($w.Count -ge 2) { $w } } 60
        $two = @($two)
        Check 'two screens: two viewer windows' ($two.Count -eq 2) "$($two.Count) windows"
        if ($two.Count -eq 2) {
            Check 'two screens: one on each monitor' ($two[0].Screen.DeviceName -ne $two[1].Screen.DeviceName) (($two | ForEach-Object { $_.Screen.DeviceName }) -join ', ')
            Check 'two screens: the second on the chosen monitor' (@($two | Where-Object { -not $_.Screen.Primary -and $_.X -eq $other.x }).Count -eq 1) "chosen $($other.name) at $($other.x)"
            foreach ($w in $two) {
                Check "two screens: full screen on $($w.Screen.DeviceName)" (Test-PvFull $w) "$($w.X),$($w.Y) $($w.W)x$($w.H)"
                $pic = Wait-For { Test-Picture $w } 20
                Check "two screens: a picture on $($w.Screen.DeviceName)" ([bool]$pic) ''
                $front = Wait-For { [E2E]::ProcessNameAt($w.X + [int]($w.W / 2), $w.Y + [int]($w.H / 2)) -eq 'GpuVMViewer' } 10
                Check "two screens: in front of other windows on $($w.Screen.DeviceName)" ([bool]$front) ([E2E]::At($w.X + [int]($w.W / 2), $w.Y + [int]($w.H / 2)))
            }
            $main = $two | Where-Object { $_.Screen.Primary } | Select-Object -First 1
            if (-not $main) { $main = $two[0] }
            $side = $two | Where-Object { $_.Handle -ne $main.Handle } | Select-Object -First 1
            [E2E]::Click($main.X + [int]($main.W / 2), $main.Y + [int]($main.H / 2))
            Start-Sleep -Milliseconds 600
            $cx = $side.X + [int]($side.W / 2); $cy = $side.Y + [int]($side.H / 2)
            for ($i = 1; $i -le 20; $i++) {
                [E2E]::Move($main.X + [int]($main.W / 2) + [int](($cx - $main.X - $main.W / 2) * $i / 20), $cy)
                Start-Sleep -Milliseconds 30
            }
            Start-Sleep -Milliseconds 500
            $c = [Lab085]::Cursor()
            Check 'two screens: the pointer crosses to the second screen' ([Math]::Abs($c[0] - $cx) -lt 5) "pointer at $($c[0]),$($c[1])"
            $before = Grab-Region ($cx - 10) ($cy - 10) 360 420
            [Lab085]::RightClick()
            Start-Sleep -Milliseconds 1500
            $after = Grab-Region ($cx - 10) ($cy - 10) 360 420
            Shot 'two-screens-menu'
            $share = Changed $before $after
            Check "two screens: a right-click on the second screen opens the machine's menu there" ($share -gt 0.15) ("{0:P0} of the area changed" -f $share)
            [Lab085]::Escape()
            Start-Sleep -Milliseconds 500
            $mx = $main.X + [int]($main.W / 2); $my = $main.Y + [int]($main.H / 2)
            for ($i = 1; $i -le 20; $i++) {
                [E2E]::Move($cx + [int](($mx - $cx) * $i / 20), $my)
                Start-Sleep -Milliseconds 30
            }
            Start-Sleep -Milliseconds 500
            $before = Grab-Region ($mx - 10) ($my - 10) 360 420
            [Lab085]::RightClick()
            Start-Sleep -Milliseconds 1500
            $after = Grab-Region ($mx - 10) ($my - 10) 360 420
            $share = Changed $before $after
            Check "two screens: back on the main screen, a right-click opens the menu there" ($share -gt 0.15) ("{0:P0} of the area changed" -f $share)
            [Lab085]::Escape()
            Shot 'two-screens'
            Stop-Process -Id $main.Pid -Force
            $gone = Wait-For { -not (Get-Process -Id $side.Pid -ErrorAction SilentlyContinue) } 15
            Check 'two screens: the second window closes with the main one' ([bool]$gone) ''
        }
    }
}
finally {
    if ($blocker) { Stop-Process -Id $blocker.Id -Force -ErrorAction SilentlyContinue }
    Close-Viewers
    try { Set-Client @{ SecondMonitor = 'none' } } catch { }
    $errors = @(Get-AppLogErrors $log $logFrom)
    Check 'no errors in the app log' ($errors.Count -eq 0) (($errors | Select-Object -First 5) -join ' | ')
    $r = @(Get-E2EResults)
    $failed = @($r | Where-Object { -not $_.Ok })
    "{0} checks, {1} failed. Shots: {2}" -f $r.Count, $failed.Count, $Out
}
