# If Remote Desktop or another console took the user's session, Sunshine sees an empty screen: tscon returns it, as SYSTEM.
if (-not ('GpuVM.Wts' -as [type])) {
    Add-Type -Namespace GpuVM -Name Wts -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint WTSGetActiveConsoleSessionId();'
}
$console = [GpuVM.Wts]::WTSGetActiveConsoleSessionId()
$explorer = Get-Process explorer -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $explorer) { return 'no-session' }
if ($explorer.SessionId -eq $console) { return 'ok' }
$task = 'GpuVM-Console'
$action = New-ScheduledTaskAction -Execute 'tscon.exe' -Argument "$($explorer.SessionId) /dest:console"
Register-ScheduledTask -TaskName $task -Action $action -User 'SYSTEM' -RunLevel Highest -Force | Out-Null
Start-ScheduledTask -TaskName $task
Start-Sleep -Seconds 3
Unregister-ScheduledTask -TaskName $task -Confirm:$false
'moved'
