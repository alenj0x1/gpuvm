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
    Set-Content -Path $script -Encoding UTF8 -Value @"
$set
Set-Content -LiteralPath '$done' -Value ok
"@
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`""
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName 'GpuVM-Clipboard' -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName 'GpuVM-Clipboard'
    for ($i = 0; $i -lt 40 -and -not (Test-Path $done); $i++) { Start-Sleep -Milliseconds 250 }
    Unregister-ScheduledTask -TaskName 'GpuVM-Clipboard' -Confirm:$false
    if (Test-Path $done) { 'ok' } else { 'timeout' }
}
finally {
    # Deleted here: the task (as the user) can only read them.
    Remove-Item -LiteralPath $file, $list -Force -ErrorAction SilentlyContinue
    Remove-GpuVMFolder -Path $drop
}
