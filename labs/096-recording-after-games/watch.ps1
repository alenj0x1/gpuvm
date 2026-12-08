<#
.SYNOPSIS
Lab 096's watcher, run beside the real layer: every second, with this PC's time, the new lines of app.log (which has
no times of its own) and host.log, every viewer process that starts or ends (with its mode and address), and each
change of the WFP filters that let a viewer reach the machine address -Ip on Sunshine's port.
#>
param([Parameter(Mandatory)][string]$Out, [string]$Ip = '172.29.0.2')
$files = [ordered]@{ app = Join-Path $env:LOCALAPPDATA 'GpuVM\app.log'; host = 'C:\ProgramData\GpuVM\host.log' }
$from = @{}
foreach ($k in $files.Keys) { $from[$k] = if (Test-Path $files[$k]) { (Get-Item $files[$k]).Length } else { 0 } }
$xml = Join-Path $env:TEMP "lab096-wfp-$PID.xml"
$seen = @{}
$lastWfp = ''
$w = [IO.StreamWriter]::new($Out, $true); $w.AutoFlush = $true
try {
    while ($true) {
        $t = (Get-Date).ToString('HH:mm:ss.fff')
        foreach ($k in $files.Keys) {
            try {
                $fs = [IO.File]::Open($files[$k], 'Open', 'Read', 'ReadWrite,Delete')
                if ($fs.Length -lt $from[$k]) { $from[$k] = 0 }
                $null = $fs.Seek($from[$k], 'Begin')
                $r = [IO.StreamReader]::new($fs)
                $text = $r.ReadToEnd(); $from[$k] = $fs.Length; $r.Dispose()
                foreach ($line in ($text -split "`r?`n" | Where-Object { $_ })) { $w.WriteLine("$t $k  $line") }
            } catch { }
        }
        foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'GpuVMViewer.exe'" -ErrorAction SilentlyContinue)) {
            if ($seen.ContainsKey([int]$p.ProcessId)) { continue }
            $seen[[int]$p.ProcessId] = $true
            $mode = ($p.CommandLine -replace '^"[^"]*"\s*', '' -split ' ' | Select-Object -First 2) -join ' '
            $w.WriteLine("$t viewer  started pid $($p.ProcessId) at $($p.CreationDate.ToString('HH:mm:ss.fff')): $mode")
        }
        foreach ($id in @($seen.Keys | Where-Object { $seen[$_] })) {
            if (-not (Get-Process -Id $id -ErrorAction SilentlyContinue)) { $seen[$id] = $false; $w.WriteLine("$t viewer  pid $id ended") }
        }
        netsh wfp show filters file="$xml" dir=out remoteaddr=$Ip remoteport=47989 protocol=6 | Out-Null
        $state = try {
            [xml]$x = Get-Content -LiteralPath $xml -Raw
            (@($x.wfpdiag.filters.item | Where-Object { $_.displayData.name -eq 'GpuVM viewer' }) | ForEach-Object { "$($_.action.type -replace 'FWP_ACTION_','')/id$($_.filterId)" } | Sort-Object) -join ' '
        } catch { 'unreadable' }
        if ($state -ne $lastWfp) {
            $w.WriteLine("$t wfp  viewer permits to ${Ip}: $(([regex]::Matches($state, 'PERMIT')).Count) | $state")
            $lastWfp = $state
        }
        Start-Sleep -Milliseconds 700
    }
}
finally { $w.Dispose() }
