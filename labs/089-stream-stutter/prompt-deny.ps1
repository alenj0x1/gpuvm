# Lab 089: opens an administrator prompt in a machine (a task in its signed-in user's session) and answers No through
# the secure desktop as GpuVM's fallback does (admin-prompt.ps1 -Mode answer, as SYSTEM), timing each step. The
# console can't use Resolve-GpuVMAdminPrompt: only the person, in the app. Needs an elevated shell.
param([Parameter(Mandatory)][string]$Name, [int]$Runs = 3)
$guest = Join-Path $PSScriptRoot 'guest.ps1'
$script = @'
if (-not (Test-Path 'C:\Program Files\GpuVM\AdminPrompt\admin-prompt.ps1')) { 'the prompt helper is installed when the machine is first opened in GpuVM'; return }
$u =(Get-CimInstance Win32_ComputerSystem).UserName
$a = New-ScheduledTaskAction -Execute powershell.exe -Argument '-NoProfile -WindowStyle Hidden -Command Start-Process cmd -Verb RunAs'
$who = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName lab089-uac -Action $a -Principal $who -Force | Out-Null
$sw = [Diagnostics.Stopwatch]::StartNew()
Start-ScheduledTask -TaskName lab089-uac
$c = $null
while (-not $c -and $sw.Elapsed.TotalSeconds -lt 30) { $c = Get-Process consent -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $c) { Start-Sleep -Milliseconds 200 } }
Unregister-ScheduledTask -TaskName lab089-uac -Confirm:$false
if (-not $c) { 'no prompt'; return }
$open = $sw.Elapsed.TotalSeconds
Start-Sleep 2
$t = [Diagnostics.Stopwatch]::StartNew()
$r = powershell -NoProfile -ExecutionPolicy Bypass -File 'C:\Program Files\GpuVM\AdminPrompt\admin-prompt.ps1' -Mode answer -Action no -PromptId $c.Id
'prompt after {0:N1} s, answered "{1}" in {2:N1} s, closed: {3}' -f $open, ($r -join ' '), $t.Elapsed.TotalSeconds, (-not (Get-Process -Id $c.Id -ErrorAction SilentlyContinue))
'@
for ($i = 1; $i -le $Runs; $i++) {
    $out = & pwsh -File $guest -Name $Name -Script $script -TimeoutSec 90
    "run ${i}: $(@($out | Where-Object { $_ -notmatch '^--- ' }) -join ' ')"
    Start-Sleep 3
}
