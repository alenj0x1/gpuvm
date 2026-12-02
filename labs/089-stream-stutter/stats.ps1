# Lab 089: the WGC helper's 15 s counters since -Since (capture fps, copy wait, unfinished frames) in the machine.
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][datetime]$Since)
$guest = Join-Path $PSScriptRoot 'guest.ps1'
$s = $Since.ToString('yyyy-MM-dd HH:mm:ss')
$script = @"
`$u = (Get-CimInstance Win32_ComputerSystem).UserName.Split('\')[-1]
`$logs = Get-ChildItem "C:\Users\`$u\AppData\Roaming\Sunshine\wgc-helper\*.log" | Where-Object LastWriteTime -ge ([datetime]'$s')
foreach (`$f in `$logs) { Get-Content `$f.FullName | Where-Object { `$_.Substring(1, 19) -ge '$s' } | Select-String 'capture diagnostics|copy wait|unfinished frames|handed over' | ForEach-Object { `$_.Line } }
"@
& pwsh -File $guest -Name $Name -Script $script -TimeoutSec 60 | ForEach-Object {
    if ($_ -match '^\[(\S+ \S+)\].*capture_fps=([\d.]+)') { "{0} fps={1:N0}" -f $Matches[1].Substring(11, 8), [double]$Matches[2] }
    elseif ($_ -match '^\[(\S+ \S+)\].*copy wait: copies=(\d+) avg_us=(\d+) max_us=(\d+)') { "{0}   copy avg={1}us max={2}us" -f $Matches[1].Substring(11, 8), $Matches[3], $Matches[4] }
    elseif ($_ -match '^\[(\S+ \S+)\].*unfinished frames: finished=(\d+) taken_as_is=(\d+) avg_wait_us=(\d+) max_wait_us=(\d+)') { "{0}   unfinished={1} asis={2} avg={3}us max={4}us" -f $Matches[1].Substring(11, 8), $Matches[2], $Matches[3], $Matches[4], $Matches[5] }
    elseif ($_ -match 'handed over') { } else { $_ }
}
