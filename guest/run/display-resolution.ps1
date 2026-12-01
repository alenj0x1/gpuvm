# The display's mode, set in the signed-in user's session by guest\set-resolution.ps1 (its text in $code).
param($code, $width, $height, $fps, $folderCode, $second = '', $secondHz = 0)
if ($second -notin @('', 'left', 'right')) { return [pscustomobject]@{ ok = $false; error = 'Invalid side for the second screen.' } }
. ([scriptblock]::Create($folderCode))
# The script goes in admin-only C:\GpuVM; the user's task answers through a folder the administrator only reads.
$dir = 'C:\GpuVM'
Protect-GpuVMGuestRoot -Path $dir
$script = Join-Path $dir 'set-resolution.ps1'
Remove-GpuVMItem -Path $script
Set-Content -Path $script -Value $code -Encoding UTF8
$user = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $user) { return [pscustomobject]@{ ok = $false; error = 'No one is signed in on the screen.' } }
$drop = New-GpuVMUserFolder -Root $dir -User $user
try {
    $out = Join-Path $drop 'resolution.json'
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`" -Width $width -Height $height -Refresh $fps -Out `"$out`"$(if ($second) { " -Second $second -SecondRefresh $([int]$secondHz)" })"
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName 'GpuVM-Resolution' -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName 'GpuVM-Resolution'
    # 15 s, and up to a minute while the task still runs: right after the first sign-in its PowerShell takes longer.
    for ($i = 0; $i -lt 120 -and -not (Test-Path -LiteralPath $out -PathType Leaf); $i++) {
        if ($i -ge 30 -and (Get-ScheduledTask -TaskName 'GpuVM-Resolution').State -ne 'Running') { break }
        Start-Sleep -Milliseconds 500
    }
    Unregister-ScheduledTask -TaskName 'GpuVM-Resolution' -Confirm:$false
    if (Test-Path -LiteralPath $out -PathType Leaf) { Get-Content -Raw -LiteralPath $out | ConvertFrom-Json } else { [pscustomobject]@{ ok = $false; error = 'The task didn''t answer.' } }
}
finally { Remove-GpuVMFolder -Path $drop }
