#Requires -Version 7.3
<#
.SYNOPSIS
Lab 085: measures the second screen's pointer with the main viewer frozen (suspended), to tell whether the two
windows fight over the machine's pointer. The machine must be open with two screens. Resumes it afterwards.
#>
param([int]$Seconds = 12)
$ErrorActionPreference = 'Stop'
if (-not ('Freeze085' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Freeze085 {
  [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);
  [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);
}
'@
}
Add-Type -AssemblyName System.Windows.Forms
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
$main = Get-Process GpuVMViewer | Where-Object { $p = $_; @([E2E]::WindowsOf([uint32]$p.Id) | Where-Object { [Windows.Forms.Screen]::FromHandle($_).Primary -and ([E2E]::Rect($_))[2] -gt 400 }).Count -gt 0 } | Select-Object -First 1
if (-not $main) { throw 'No main viewer on the main monitor.' }
& (Join-Path $PSScriptRoot 'smooth.ps1') -X -1920 -Width 1920 -Sweeps 2 -Label 'second, main running'
[Freeze085]::NtSuspendProcess($main.Handle) | Out-Null
try { & (Join-Path $PSScriptRoot 'smooth.ps1') -X -1920 -Width 1920 -Sweeps 2 -Label 'second, main frozen' }
finally { [Freeze085]::NtResumeProcess($main.Handle) | Out-Null }
