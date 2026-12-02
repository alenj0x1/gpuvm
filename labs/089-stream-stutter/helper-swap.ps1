# Lab 089: puts a WGC helper build in a running machine without dropping its viewer (the running helper is ended and
# Sunshine starts the new file in ~1 s); -Restore puts back the helper it had before the first swap (kept as
# sunshine_wgc_capture.exe.orig089). Through GpuVM's agent channel (sys.write, sys.exec). Run elevated.
param([Parameter(Mandatory)][string]$Name, [string]$Helper, [switch]$Restore)
$ErrorActionPreference = 'Stop'
$host_exe = 'C:\Program Files\GpuVM\gpuvm-host.exe'
$guest = Join-Path $PSScriptRoot 'guest.ps1'
$temp = 'C:\Windows\Temp\wgc-lab089.exe'
if ($Helper) {
    $bytes = [IO.File]::ReadAllBytes((Resolve-Path $Helper))
    $chunk = 4MB
    for ($off = 0; $off -lt $bytes.Length; $off += $chunk) {
        $piece = Join-Path ([IO.Path]::GetTempPath()) 'lab089-piece.bin'
        [IO.File]::WriteAllBytes($piece, $bytes[$off..([Math]::Min($off + $chunk, $bytes.Length) - 1)])
        $p = @{ path = $temp; offset = $off } | ConvertTo-Json -Compress
        $r = & $host_exe hcs ask $Name sys.write $p --blob $piece --timeout 120 2>&1 | Select-Object -Last 1
        if ($r -notmatch '"ok":true') { throw "sys.write failed: $r" }
    }
    "sent $($bytes.Length) bytes"
}
$script = @"
`$dir = 'C:\Program Files\Sunshine\tools'
`$dst = "`$dir\sunshine_wgc_capture.exe"
if (-not (Test-Path "`$dst.orig089")) { Copy-Item `$dst "`$dst.orig089" }
`$src = if ('$Restore' -eq 'True') { "`$dst.orig089" } else { '$temp' }
Remove-Item "`$dst.old" -Force -ErrorAction SilentlyContinue
Rename-Item `$dst "`$dst.old"
Copy-Item `$src `$dst
Get-Process sunshine_wgc_capture -ErrorAction SilentlyContinue | Stop-Process -Force
if ('$Restore' -eq 'True') { Remove-Item "`$dst.orig089" -Force }
Start-Sleep 6
`$u = (Get-CimInstance Win32_ComputerSystem).UserName.Split('\')[-1]
`$f = Get-ChildItem "C:\Users\`$u\AppData\Roaming\Sunshine\wgc-helper" -Filter *.log | Sort-Object Name | Select-Object -Last 1
"helper `$((Get-FileHash `$dst).Hash.Substring(0, 12)) log `$(`$f.Name)"
"@
& pwsh -File $guest -Name $Name -Script $script -TimeoutSec 90
