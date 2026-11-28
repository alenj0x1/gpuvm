# guest\admin-prompt.ps1 (its text in $code) as a SYSTEM task at startup, so administrator prompts show in GpuVM.
param($code, $hash, $dir)
$file = Join-Path $dir 'admin-prompt.ps1'
$task = Get-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -ErrorAction SilentlyContinue
if ((Test-Path $file) -and (Get-FileHash -Algorithm SHA256 $file).Hash -eq $hash -and $task) {
    if ($task.State -ne 'Running') { Start-ScheduledTask -TaskName 'GpuVM-AdminPrompt' }
    return 'unchanged'
}
# Under Program Files: only administrators can change what runs as SYSTEM.
New-Item -ItemType Directory -Force $dir | Out-Null
[IO.File]::WriteAllText($file, $code, [Text.UTF8Encoding]::new($true))
$exe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$action = New-ScheduledTaskAction -Execute $exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$file`" -Mode watch"
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
if ($task) { Stop-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -ErrorAction SilentlyContinue }
Register-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -Action $action -Trigger (New-ScheduledTaskTrigger -AtStartup) `
    -User SYSTEM -RunLevel Highest -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName 'GpuVM-AdminPrompt'
'installed'
