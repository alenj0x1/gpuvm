# Answers the open administrator prompt as SYSTEM (reaching the secure desktop needs it), through admin-prompt.ps1.
param($answer, $promptId, $dir)
$file = Join-Path $dir 'admin-prompt.ps1'
if (-not (Test-Path $file)) { return 'error: it isn''t installed' }
$out = Join-Path $dir 'answer.txt'
Remove-Item $out -ErrorAction SilentlyContinue
$exe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$action = New-ScheduledTaskAction -Execute $exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command `"& '$file' -Mode answer -Action $answer -PromptId $promptId | Set-Content '$out'`""
Register-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer' -Action $action -User SYSTEM -RunLevel Highest -Force | Out-Null
try {
    Start-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer'
    for ($i = 0; $i -lt 60 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 250 }
    if (Test-Path $out) { (Get-Content $out -Raw).Trim() } else { 'error: no answer' }
}
finally { Unregister-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer' -Confirm:$false -ErrorAction SilentlyContinue }
