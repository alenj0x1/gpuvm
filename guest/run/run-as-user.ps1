param([string]$File, [string[]]$Arguments)
$user = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $user) { return @{ finished = $false; error = 'nobody is signed in on the VM' } }
$task = "GpuVM-App-$([guid]::NewGuid().ToString('n'))"
$action = if ($Arguments) { New-ScheduledTaskAction -Execute $File -Argument ($Arguments -join ' ') } else { New-ScheduledTaskAction -Execute $File }
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Force | Out-Null
try {
    Start-ScheduledTask -TaskName $task
    # 0x41301: running; 0x41303: has not run yet.
    $code = 0x41303
    for ($i = 0; $i -lt 300; $i++) {
        Start-Sleep -Seconds 2
        $code = (Get-ScheduledTaskInfo -TaskName $task).LastTaskResult
        if ($code -notin 0x41301, 0x41303) { break }
    }
}
finally { Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue }
@{ finished = $code -notin 0x41301, 0x41303; code = $code }
