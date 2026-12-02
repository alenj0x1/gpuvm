# Runs a PowerShell script in a GpuVM guest through the agent (sys.exec) and prints stdout/stderr/exit.
# Usage: pwsh -File guest.ps1 -Name w1chk1 -Script 'bcdedit /enum {default}' [-TimeoutSec 120]
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Script, [int]$TimeoutSec = 120)
$full = "`$ProgressPreference='SilentlyContinue'; " + $Script
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($full))
$p = @{ file = 'WindowsPowerShell\v1.0\powershell.exe'; args = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc); timeoutMs = $TimeoutSec * 1000 } | ConvertTo-Json -Compress
$out = & 'C:\Program Files\GpuVM\gpuvm-host.exe' hcs ask $Name sys.exec $p --timeout ($TimeoutSec + 15) 2>&1 | Select-Object -Last 1
$j = try { $out | ConvertFrom-Json } catch { $null }
if (-not ($j.ok -and $j.result.ok)) { "ASK FAILED: $out"; exit 1 }
$x = $j.result.result
"$($x.stdout)".TrimEnd()
if ("$($x.stderr)".Trim()) { "--- stderr:"; "$($x.stderr)".TrimEnd() }
"--- exit $($x.exitCode)"
