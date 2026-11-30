# Puts text, a PNG or received files on the clipboard of the user signed in at the machine's screen.
param($kind, $payloadBase64, $receivedIn, [string[]]$received, $folderCode)
[byte[]]$payload = if ($payloadBase64) { [Convert]::FromBase64String($payloadBase64) } else { $null }
. ([scriptblock]::Create($folderCode))
# The clipboard belongs to the user's session: a task there sets it and answers through a folder the administrator only reads.
$dir = 'C:\GpuVM'
Protect-GpuVMGuestRoot -Path $dir
$file = Join-Path $dir 'clipboard.bin'
$list = Join-Path $dir 'clipboard.txt'
$script = Join-Path $dir 'set-clipboard.ps1'
$user = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $user) { return 'nosession' }
$drop = New-GpuVMUserFolder -Root $dir -User $user
try {
    $done = Join-Path $drop 'clipboard.done'
    foreach ($old in $file, $list, $script) { Remove-GpuVMItem -Path $old }
    if ($kind -eq 'files') {
        $paths = $received | ForEach-Object { Join-Path $receivedIn $_ }
        [IO.File]::WriteAllLines($list, [string[]]$paths, [Text.UTF8Encoding]::new($false))
    }
    else { [IO.File]::WriteAllBytes($file, $payload) }
    $set = switch ($kind) {
        'text' { "Set-Clipboard -Value ([IO.File]::ReadAllText('$file', [Text.Encoding]::UTF8))" }
        'image' {
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing`n" +
            "`$img = [Drawing.Image]::FromStream([IO.MemoryStream]::new([IO.File]::ReadAllBytes('$file')))`n" +
            "[Windows.Forms.Clipboard]::SetImage(`$img)"
        }
        'files' { "Set-Clipboard -Path (Get-Content -Encoding UTF8 -LiteralPath '$list')" }
    }
    # Another program can hold the clipboard open for a moment: tried again, and a failure answers with its reason.
    Set-Content -Path $script -Encoding UTF8 -Value @"
`$ErrorActionPreference = 'Stop'
`$answer = 'ok'
for (`$try = 1; `$try -le 10; `$try++) {
    try {
        $set
        `$answer = 'ok'; break
    }
    catch { `$answer = "error: `$(`$_.Exception.Message)"; Start-Sleep -Milliseconds 300 }
}
Set-Content -LiteralPath '$done' -Value `$answer
"@
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`""
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName 'GpuVM-Clipboard' -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName 'GpuVM-Clipboard'
    for ($i = 0; $i -lt 100 -and -not (Test-Path $done); $i++) { Start-Sleep -Milliseconds 250 }
    $task = Get-ScheduledTask -TaskName 'GpuVM-Clipboard' -ErrorAction SilentlyContinue
    $info = if ($task) { "$($task.State), last result 0x$('{0:X}' -f ($task | Get-ScheduledTaskInfo).LastTaskResult)" } else { 'no task' }
    # A copy that hangs (a clipboard owner that doesn't answer) isn't left running in the user's session.
    if (-not (Test-Path $done)) { Stop-ScheduledTask -TaskName 'GpuVM-Clipboard' -ErrorAction SilentlyContinue }
    Unregister-ScheduledTask -TaskName 'GpuVM-Clipboard' -Confirm:$false
    if (Test-Path $done) { "$(Get-Content -LiteralPath $done -Raw)".Trim() } else { "timeout: $info" }
}
finally {
    # Deleted here: the task (as the user) can only read them.
    Remove-Item -LiteralPath $file, $list -Force -ErrorAction SilentlyContinue
    Remove-GpuVMFolder -Path $drop
}
