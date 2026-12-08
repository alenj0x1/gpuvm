#Requires -Version 7.3
<#
.SYNOPSIS
Lab 096: why the agent's recording sometimes can't open its viewer right after games mode restarts the machine.

.DESCRIPTION
The real layer's path, cycle after cycle on one disposable machine with the GPU taken by an agent (so GpuVM's light
recording opens its own viewer whenever the machine is ready): games mode is switched (on, then off, alternately)
from the machine's page with "Shut down and apply", the games probe reads the machine as R80-R85 do, and the agent
opens the viewer as R14 does.

Each cycle records, with this PC's time: every new line of app.log and host.log (app.log has no times of its own),
every viewer process that starts, every viewer log, and from inside the machine (as SYSTEM over hvsocket, which
doesn't use the machine's network) its clock, its boot time, Sunshine's process and every System event about
services, the display and shutdowns since the cycle began, plus Application errors of sunshine.exe.

A cycle counts as reproduced when app.log gets "couldn't open the viewer" or a viewer log says "Failed to connect".
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [int]$Cycles = 8,
    [string]$Template = 'agent-tpl',
    [string]$Out = (Join-Path $PSScriptRoot "out\$(Get-Date -Format yyyyMMdd-HHmmss)")
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $Real 'Real.psm1') -Force -DisableNameChecking
. (Join-Path $Real 'checks.ps1')
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'
$hostExe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm-host.exe'
$labStart = Get-Date
Write-Real "Lab 096 on the installed GpuVM; evidence in $Out"
if (-not (Invoke-Preflight -Template $Template -MemoryGB 4.6)) { exit 2 }

$tag = '{0:x6}' -f (Get-Random -Maximum 0xFFFFFF)
$S = [pscustomobject]@{ GpuReset = $null; Mcp = $null; Vm = "e2e-gpu-$tag"; Rp = "e2e-rp-$tag"; Tag = $tag; Template = $Template; Out = $Out; Exe = $exe; Hidden = $false; ShownAt = [datetime]::MinValue; Expected = [System.Collections.Generic.List[string]]::new(); Restore = [System.Collections.Generic.List[string]]::new(); Settings = [ordered]@{}; Started = (Get-Date) }
$logs = @(
    [pscustomobject]@{ Name = 'host.log'; Path = 'C:\ProgramData\GpuVM\host.log'; From = 0; Seen = 0 }
    [pscustomobject]@{ Name = 'app.log'; Path = (Join-Path $env:LOCALAPPDATA 'GpuVM\app.log'); From = 0; Seen = 0 }
)
foreach ($l in $logs) { $l.From = Get-LogSize $l.Path; $l.Seen = $l.From }
$S | Add-Member -NotePropertyName Logs -NotePropertyValue $logs
Start-RealRun $Out
$cyclesFile = Join-Path $Out 'cycles.jsonl'
$timeline = Join-Path $Out 'timeline.txt'
$marks = Join-Path $Out 'marks.txt'
$stopWhy = $null

function Write-Line([string]$Path, $Object) { Add-Content -LiteralPath $Path -Value ($Object | ConvertTo-Json -Compress -Depth 6) }

# New lines of app.log and host.log, and viewer processes, stamped with this PC's time once a second.
$watch = Start-ThreadJob -ArgumentList $timeline, $logs[1].Path, $logs[0].Path, $logs[1].From, $logs[0].From -ScriptBlock {
    param($Path, $App, $HostLog, $AppFrom, $HostFrom)
    $w = [IO.StreamWriter]::new($Path, $true); $w.AutoFlush = $true
    $from = @{ app = [long]$AppFrom; host = [long]$HostFrom }
    $files = @{ app = $App; host = $HostLog }
    $seen = @{}
    try {
        while ($true) {
            $t = (Get-Date).ToString('HH:mm:ss.fff')
            foreach ($k in 'app', 'host') {
                try {
                    $fs = [IO.File]::Open($files[$k], 'Open', 'Read', 'ReadWrite,Delete')
                    if ($fs.Length -lt $from[$k]) { $from[$k] = 0 }
                    $null = $fs.Seek($from[$k], 'Begin')
                    $r = [IO.StreamReader]::new($fs)
                    $text = $r.ReadToEnd(); $from[$k] = $fs.Length; $r.Dispose()
                    foreach ($line in ($text -split "`r?`n" | Where-Object { $_ -and $_ -notmatch '^cover:' })) { $w.WriteLine("$t $k  $line") }
                } catch { }
            }
            foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'GpuVMViewer.exe'" -ErrorAction SilentlyContinue)) {
                if ($seen[$p.ProcessId]) { continue }
                $seen[$p.ProcessId] = $true
                $w.WriteLine("$t viewer  started pid $($p.ProcessId) at $($p.CreationDate.ToString('HH:mm:ss.fff')): $(($p.CommandLine -split ' ' | Select-Object -Skip 1 -First 3) -join ' ')")
            }
            foreach ($id in @($seen.Keys)) {
                if ($seen[$id] -and -not (Get-Process -Id $id -ErrorAction SilentlyContinue)) { $seen[$id] = $false; $w.WriteLine("$t viewer  pid $id ended") }
            }
            Start-Sleep -Milliseconds 1000
        }
    }
    finally { $w.Dispose() }
}

$guestProbe = @'
$since = [datetime]::ParseExact('SINCE', 'yyyy-MM-dd HH:mm:ss', $null)
"GUEST-NOW $((Get-Date).ToString('HH:mm:ss.fff'))"
"BOOT $((Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToString('HH:mm:ss'))"
foreach ($p in @(Get-Process sunshine -ErrorAction SilentlyContinue)) { "SUNSHINE pid $($p.Id) started $($p.StartTime.ToString('HH:mm:ss.fff'))" }
$ev = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $since } -ErrorAction SilentlyContinue | Where-Object {
    ($_.Id -in 7036, 7031, 7034, 7040, 7045, 6005, 6006, 6008, 1074, 41) -or $_.ProviderName -match 'Display|nvlddmkm|IddCx|Kernel-PnP|Kernel-Power'
})
$ev += @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $since } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'sunshine' })
foreach ($e in ($ev | Sort-Object TimeCreated)) {
    $m = (($e.Message -split "`r?`n")[0])
    if ($e.Id -eq 7036 -and $m -notmatch 'Sunshine|Display|GpuVM|Spooler|Audio|Hyper-V') { continue }
    "EV $($e.TimeCreated.ToString('HH:mm:ss.fff')) $($e.Id) $($e.ProviderName) $m"
}
$log = 'C:\Program Files\Sunshine\config\sunshine.log'
if (Test-Path $log) { "SUNLOG-FIRST $((Get-Content $log -TotalCount 1))"; Get-Content $log -Tail 400 | Where-Object { $_ -match 'Error|Fatal|restart|Shutting|Exit|Terminat|stopped|Configuration UI|Starting|display|Display|output_name' } | Select-Object -Last 60 | ForEach-Object { "SUNLOG $_" } }
"GP-END"
'@

function Read-Guest([datetime]$Since) {
    $cmd = $guestProbe -replace 'SINCE', $Since.ToString('yyyy-MM-dd HH:mm:ss')
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
    $ask = @{ file = 'WindowsPowerShell/v1.0/powershell.exe'; args = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc); timeoutMs = 60000 } | ConvertTo-Json -Compress
    $hostNow = (Get-Date).ToString('HH:mm:ss.fff')
    $out = & $hostExe hcs ask $S.Vm sys.exec $ask --timeout 75 2>&1 | Out-String
    $text = try { $j = $out | ConvertFrom-Json; if ($j.ok) { [string]$j.result.result.stdout } else { $out } } catch { $out }
    "HOST-NOW $hostNow`n$text"
}

function Get-NewViewerLogs([long]$Since, [string]$Name) {
    $found = @(Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA 'Packages\gpuvm.viewer.*\AC\Viewer\logs\Moonlight-*.log') -ErrorAction SilentlyContinue |
        Where-Object { [long]($_.BaseName -replace '\D', '') -ge $Since } | Sort-Object Name)
    $i = 0
    foreach ($l in $found) {
        $i++
        Copy-Item -LiteralPath $l.FullName -Destination (Join-Path $Out "$Name-viewer-$i.log") -ErrorAction SilentlyContinue
        $started = [DateTimeOffset]::FromUnixTimeSeconds([long]($l.BaseName -replace '\D', '')).LocalDateTime.ToString('HH:mm:ss')
        $text = Get-Content -LiteralPath $l.FullName -Raw -ErrorAction SilentlyContinue
        [pscustomobject]@{ File = "$Name-viewer-$i.log"; Started = $started; Failed = [bool]($text -match 'Failed to connect'); Offline = [bool]($text -match 'is now offline'); Streamed = [bool]($text -match 'Starting video stream') }
    }
}

function Write-Mark([string]$Text) { Add-Content -LiteralPath $marks -Value "$((Get-Date).ToString('HH:mm:ss.fff')) lab  $Text" }

# A trial is the real layer's path on a new machine, whose first opening pairs the viewer: games mode on, games mode
# off, the games probe, then the agent's open_viewer.
try {
    $S.Mcp = Start-Mcp $exe 'Recording restart lab' (Join-Path $Out 'mcp.log')
    for ($n = 1; $n -le $Cycles; $n++) {
        $S.Tag = '{0:x6}' -f (Get-Random -Maximum 0xFFFFFF); $S.Vm = "e2e-gpu-$($S.Tag)"; $S.Rp = "e2e-rp-$($S.Tag)"
        $t0 = Get-Date
        $since = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $appFrom = Get-LogSize $logs[1].Path
        Write-Mark "== trial ${n}: $($S.Vm)"
        Test-AgentMachine $S
        if (-not $S.Ready) { throw 'the disposable machine never got ready' }
        $first = Get-GamesState $S 60
        if ($first.NVSTORE -ne 'True') { throw "the machine's Windows has no NVIDIA driver files from this PC ($(Format-Probe $first))" }
        $times = [ordered]@{}
        foreach ($on in $true, $false) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $err = Set-Games $S 'games' $on
            $times["games$(if ($on) { 'On' } else { 'Off' })"] = [int]$sw.Elapsed.TotalSeconds
            Write-Mark "games $(if ($on) { 'on' } else { 'off' }) applied in $([int]$sw.Elapsed.TotalSeconds) s$(if ($err) { ": $err" })"
            if ($err) { throw "games mode $(if ($on) { 'on' } else { 'off' }): $err" }
            $p = Get-GamesState $S
            Write-Mark "games probe read (NVAPI_ORIG=$($p.NVAPI_ORIG))"
        }
        $timed = Open-ViewerTimed $S $S.Vm 300 "trial-$n"
        Write-Mark "open_viewer answered in $($timed.Seconds) s: $($timed.Result.Text -replace '\s+', ' ')"
        Start-Sleep -Seconds 20
        $viewers = @(Get-NewViewerLogs $since "t$n")
        $guest = Read-Guest $t0
        Set-Content -LiteralPath (Join-Path $Out "trial-$n-guest.txt") -Value $guest
        $appNew = Read-LogFrom $logs[1].Path $appFrom
        $recordingFailed = [bool]($appNew -match "couldn't open the viewer")
        $r = [ordered]@{ n = $n; vm = $S.Vm; at = $t0.ToString('HH:mm:ss'); times = $times; openSeconds = $timed.Seconds; openText = $timed.Result.Text; viewers = $viewers; recordingFailed = $recordingFailed; viewerFailed = [bool]@($viewers | Where-Object Failed).Count }
        Write-Line $cyclesFile $r
        Write-Real ("trial {0}: games on {1} s, off {2} s, open {3} s, viewers {4} ({5} failed), recording failed: {6}" -f $n, $times.gamesOn, $times.gamesOff, $timed.Seconds, $viewers.Count, @($viewers | Where-Object Failed).Count, $recordingFailed)
        $null = Invoke-Tool $S.Mcp 'destroy' @{ machine = $S.Vm; force = $true } 60
        $null = Wait-For { -not @(Get-Machines | Where-Object name -eq $S.Vm).Count } 120 2000
        Write-Mark "destroyed $($S.Vm)"
    }
}
catch { $stopWhy = "stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))"; Write-Real $stopWhy }
finally {
    try { Close-Run $S } catch { Write-Real "close: $($_.Exception.Message)" }
    $null = Clear-RealLeftovers
    Start-Sleep -Seconds 2
    Stop-Job $watch -ErrorAction SilentlyContinue; Remove-Job $watch -Force -ErrorAction SilentlyContinue
    $cy = @(Get-Content -LiteralPath $cyclesFile -ErrorAction SilentlyContinue | ConvertFrom-Json)
    $sum = [ordered]@{ started = $labStart.ToString('o'); ended = (Get-Date).ToString('o'); stop = $stopWhy; trials = $cy.Count; recordingFailed = @($cy | Where-Object recordingFailed).Count; viewerFailed = @($cy | Where-Object viewerFailed).Count }
    $sum | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $Out 'summary.json')
    Write-Real "== summary: $($sum.trials) trials, recording failed in $($sum.recordingFailed), a viewer failed in $($sum.viewerFailed); stop: $(if ($stopWhy) { $stopWhy } else { 'all trials done' })"
}
