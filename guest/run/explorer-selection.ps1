# What is selected in File Explorer, read in the session of the user signed in at the machine's screen.
param($folderCode)
. ([scriptblock]::Create($folderCode))
# The script is in admin-only C:\GpuVM; the answer comes back through a folder the administrator only reads.
$dir = 'C:\GpuVM'
Protect-GpuVMGuestRoot -Path $dir
$script = Join-Path $dir 'get-selection.ps1'
$user = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $user) { return @{ state = 'nosession' } }
$drop = New-GpuVMUserFolder -Root $dir -User $user
try {
    $out = Join-Path $drop 'selection.txt'
    Remove-GpuVMItem -Path $script
    Set-Content -Path $script -Encoding UTF8 -Value @"
Add-Type -Namespace GpuVM -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow();'
`$front = [GpuVM.W]::GetForegroundWindow().ToInt64()
`$windows = @((New-Object -ComObject Shell.Application).Windows()) | Where-Object { `$_.Document -and `$_.Document.SelectedItems }
`$windows = @(`$windows | Where-Object { `$_.HWND -eq `$front }) + @(`$windows | Where-Object { `$_.HWND -ne `$front })
`$paths = foreach (`$w in `$windows) { `$sel = @(`$w.Document.SelectedItems() | ForEach-Object { `$_.Path } | Where-Object { `$_ -match '^[A-Za-z]:\\' }); if (`$sel) { `$sel; break } }
[IO.File]::WriteAllLines('$out', [string[]]@(`$paths), [Text.UTF8Encoding]::new(`$false))
"@
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`""
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName 'GpuVM-Selection' -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName 'GpuVM-Selection'
    for ($i = 0; $i -lt 40 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 250 }
    Unregister-ScheduledTask -TaskName 'GpuVM-Selection' -Confirm:$false
    if (-not (Test-Path $out)) { return @{ state = 'timeout' } }
    Start-Sleep -Milliseconds 100
    $paths = @(Get-Content -LiteralPath $out -Encoding UTF8 | Where-Object { $_ })
    @{ state = 'ok'; paths = $paths }
}
finally { Remove-GpuVMFolder -Path $drop }
