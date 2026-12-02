# Lab 089: scripts\dev-install.ps1 with Cargo on -Jobs cores at below-normal priority, so a running machine and its
# viewer keep the PC while GpuVM builds.
param([int]$Jobs = 3)
$env:CARGO_BUILD_JOBS = "$Jobs"
$log = Join-Path $PSScriptRoot 'out\install.log'
$p = Start-Process pwsh -ArgumentList '-NoProfile', '-File', (Join-Path $PSScriptRoot '..\..\scripts\dev-install.ps1') -NoNewWindow -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError "$log.err"
try { $p.PriorityClass = 'BelowNormal' } catch { }
$p.WaitForExit()
Get-Content $log -Tail 4
"exit $($p.ExitCode)"
