#Requires -Version 7.3
<#
.SYNOPSIS
Lab 095: which part of an open viewer makes the PC's display driver time out (TDR) when the machine's administrator
prompt comes and goes.

.DESCRIPTION
One disposable machine with the GPU and its viewer in front, as in the real layer's person-input step. Each cycle is
the real layer's R60 path: the agent starts an elevated cmd, the machine switches to its secure desktop, the person's
click takes control, Escape answers No and the machine goes back to the agent.

Four arms, one viewer session each: the viewer decodes on the GPU or in software (videodec in the machine's own
viewer sandbox ini), and GpuVM encodes or doesn't (the last 30 s and the agent's light recording, both on or both off).
Each arm proves its switch with the GPU engine counters of the viewer's process before it measures, and is skipped
when it can't. Arms run in rounds, the second round in the reverse order.

A GPU engine sampler (1 s) and a copier of LiveKernelReports dumps run the whole time. The lab stops at -MaxResets
display driver resets or when DWM isn't running after one.
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [int]$Cycles = 8,
    [int]$Rounds = 2,
    [int]$MaxResets = 2,
    [string]$Template = 'agent-tpl',
    [string]$Out = (Join-Path $PSScriptRoot "out\$(Get-Date -Format yyyyMMdd-HHmmss)")
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $Real 'Real.psm1') -Force -DisableNameChecking
. (Join-Path $Real 'checks.ps1')
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'
$labStart = Get-Date
Write-Real "Lab 095 on the installed GpuVM; evidence in $Out"
if (-not (Invoke-Preflight -Template $Template -MemoryGB 4.6)) { exit 2 }

$dumps = Start-ThreadJob -ArgumentList $Out -ScriptBlock {
    param($Out)
    $root = Join-Path $env:SystemRoot 'LiveKernelReports'
    $known = @{}
    Get-ChildItem $root -Recurse -Filter *.dmp -ErrorAction SilentlyContinue | ForEach-Object { $known[$_.FullName] = $_.LastWriteTimeUtc }
    while ($true) {
        foreach ($f in @(Get-ChildItem $root -Recurse -Filter *.dmp -ErrorAction SilentlyContinue)) {
            if ($known[$f.FullName] -eq $f.LastWriteTimeUtc) { continue }
            try { Copy-Item -LiteralPath $f.FullName (Join-Path $Out "gpu-reset-$($f.Name)") -Force -ErrorAction Stop; $known[$f.FullName] = $f.LastWriteTimeUtc; "copied $($f.Name)" } catch { }
        }
        Start-Sleep -Milliseconds 250
    }
}

# GPU engine use per process and engine type, every second; only lines above 0.5 %.
$engines = Start-ThreadJob -ArgumentList (Join-Path $Out 'gpu-engines.csv') -ScriptBlock {
    param($Path)
    $w = [IO.StreamWriter]::new($Path, $false); $w.AutoFlush = $true
    $w.WriteLine('time,pid,process,engine,util')
    try {
        # One read per call: -Continuous expands the wildcard once and misses every process started later.
        & { while ($true) { Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction SilentlyContinue } } | ForEach-Object {
            $t = $_.Timestamp.ToString('HH:mm:ss')
            $names = @{}; Get-Process | ForEach-Object { $names[$_.Id] = $_.ProcessName }
            $_.CounterSamples | Where-Object CookedValue -gt 0.5 | ForEach-Object {
                if ($_.InstanceName -match '^pid_(\d+)_.*engtype_(.+)$') { [pscustomobject]@{ Pid = [int]$Matches[1]; Eng = $Matches[2]; U = $_.CookedValue } }
            } | Group-Object Pid, Eng | ForEach-Object {
                $p = $_.Group[0].Pid
                $w.WriteLine(('{0},{1},{2},{3},{4:N1}' -f $t, $p, $names[$p], $_.Group[0].Eng, ($_.Group | Measure-Object U -Sum).Sum))
            }
        }
    }
    finally { $w.Dispose() }
}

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
$armsFile = Join-Path $Out 'arms.jsonl'
$resets = [System.Collections.Generic.List[object]]::new()
$stopWhy = $null

function Write-Line([string]$Path, $Object) { Add-Content -LiteralPath $Path -Value ($Object | ConvertTo-Json -Compress -Depth 5) }

function Get-SandboxIni {
    $box = (@(Invoke-GpuVMCli Get-GpuVMViewerSandbox @{ Name = $S.Vm }))[0]
    $name = if ($box.sandbox) { $box.sandbox } else { [regex]::Match(($box | ConvertTo-Json -Compress -Depth 5), 'GpuVM\.Viewer\.[0-9a-fA-F]{8,}').Value }
    if (-not $name) { return $null }
    Join-Path $env:LOCALAPPDATA "Packages\$name\AC\Viewer\GpuVM\Viewer.ini"
}

# videodec: 0 automatic (the viewer's default), 2 software only.
function Set-Decoder([string]$Ini, [int]$Value) {
    $lines = [System.Collections.Generic.List[string]]@(Get-Content -LiteralPath $Ini | Where-Object { $_ -notmatch '^videodec=' })
    $i = $lines.IndexOf('[General]')
    if ($i -lt 0) { $lines.Insert(0, '[General]'); $i = 0 }
    if ($Value) { $lines.Insert($i + 1, "videodec=$Value") }
    Set-Content -LiteralPath $Ini -Value $lines
}

# Use of the viewer's process per engine type, over a few seconds.
function Measure-ViewerEngines([int]$ViewerPid, [int]$Seconds = 4) {
    $s = Get-Counter '\GPU Engine(*)\Utilization Percentage' -SampleInterval 1 -MaxSamples $Seconds -ErrorAction SilentlyContinue
    $u = @{}
    foreach ($set in $s) {
        foreach ($c in $set.CounterSamples) {
            if ($c.InstanceName -match "^pid_$($ViewerPid)_.*engtype_(.+)$") { $u[$Matches[1]] = [double]$u[$Matches[1]] + $c.CookedValue / $Seconds }
        }
    }
    $u
}

function Wait-PictureFront {
    $v = Get-Viewer
    if ($v -and -not (Test-PictureOnScreen)) { $null = [RealWin]::Front([IntPtr]$v.Handle) }
    [bool](Wait-For { Test-PictureOnScreen } 6)
}

# The viewer's command line names the machine's address, not its name; the preflight leaves no other machine on.
function Get-ViewerProcess { Get-CimInstance Win32_Process -Filter "Name = 'GpuVMViewer.exe'" -ErrorAction SilentlyContinue | Select-Object -First 1 }

# The viewer ends through the panel's Disconnect, with its picture shown (Settings hides it); a new one reads the ini.
function Close-Viewer {
    $p = Get-ViewerProcess
    if (-not $p) { return 'none running' }
    $null = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 60 } 80
    $null = Wait-For { Test-PictureOnScreen } 15
    $null = Open-Panel
    $quit = Wait-For { Find-WidgetButton '^(Actions|Acciones)$' '^(Disconnect|Desconectar)$' } 5
    $how = 'Disconnect'
    if ($quit) { Show-Element $quit; $null = Use-Element $quit } else { $how = 'no Disconnect button' }
    $gone = Wait-For { -not (Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue) } 20
    if (-not $gone) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue; $how += ', then ended'; $gone = Wait-For { -not (Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue) } 10 }
    "pid $($p.ProcessId) by $how, gone: $([bool]$gone)"
}

function Stop-AgentRecording {
    $null = Open-Panel
    $cap = Get-Widget '^(Capture|Captura)$'
    if ($cap) { Show-Element $cap }
    $stop = Wait-For { Find-WidgetButton '^(Capture|Captura)$' '^(Stop|Detener)\b' } 6
    $saved = if ($stop -and (Use-Element $stop)) { [bool](Wait-Notch 'Recording saved|Grabaci.n guardada' 20) } else { $false }
    $null = Close-Panel
    $saved
}

function Open-Arm($Arm, [string]$Ini) {
    $replay = Set-Pref $S 'last 30 s' $(if ($Arm.Encode) { 'On' } else { 'Off' })
    Set-Decoder $Ini $(if ($Arm.Software) { 2 } else { 0 })
    $before = (Get-ViewerProcess).ProcessId
    $closed = Close-Viewer
    Start-Sleep -Seconds 3
    $timed = Open-ViewerTimed $S $S.Vm 300 "arm-$($Arm.Name)"
    $shown = [bool](Wait-For { Test-PictureOnScreen } 20)
    if ($shown) { $S.ShownAt = Get-Date }
    $null = Wait-For { ((Get-Date) - $S.ShownAt).TotalSeconds -ge 8 } 12
    # The agent's light recording starts on its own once the picture is up; it is confirmed before it is stopped.
    Start-Sleep -Seconds 4
    $stopped = if (-not $Arm.Encode) { Stop-AgentRecording } else { $null }
    Invoke-HandBack $S "after opening $($Arm.Name)"
    $null = Wait-PictureFront
    $v = Get-Viewer
    $cpu0 = if ($v) { (Get-Process -Id $v.Pid -ErrorAction SilentlyContinue).TotalProcessorTime.TotalSeconds }
    $u = if ($v) { Measure-ViewerEngines $v.Pid 5 } else { @{} }
    $cpu = if ($v -and $null -ne $cpu0) { ((Get-Process -Id $v.Pid -ErrorAction SilentlyContinue).TotalProcessorTime.TotalSeconds - $cpu0) / 5 * 100 } else { -1 }
    $dec = [double]$u['VideoDecode']
    # The recordings are encoded on the CPU (Windows' encoder): "off" is proven by the Stop that saved the agent's
    # recording and the last 30 s set to Off; the viewer's CPU is kept to compare the arms.
    $proven = $v -and $shown -and -not $replay -and (-not $before -or $v.Pid -ne $before) -and ($(if ($Arm.Software) { $dec -lt 0.5 } else { $dec -ge 0.5 })) -and ($Arm.Encode -or $stopped)
    $r = [ordered]@{ at = (Get-Date).ToString('HH:mm:ss'); arm = $Arm.Name; replaySet = $(if ($replay) { $replay } else { 'ok' }); closedBefore = $closed; pidBefore = $before; open = $timed.Result.Text; openSeconds = $timed.Seconds; shown = $shown; recordingStopped = $stopped; viewerPid = $(if ($v) { $v.Pid }); viewerCpuPercentOfCore = [math]::Round($cpu, 1); engines = $u; proven = [bool]$proven }
    Write-Line $armsFile $r
    Write-Real ("ARM {0}: viewer pid {1}, decode engine {2:N1} %, 3D {3:N1} %, copy {4:N1} %, CPU {5:N0} % of a core; recording stopped: {6}; switch proven: {7}" -f $Arm.Name, $r.viewerPid, $dec, [double]$u['3D'], [double]$u['Copy'], $cpu, $stopped, [bool]$proven)
    [bool]$proven
}

function Invoke-Cycle($Arm, [int]$N) {
    $t0 = Get-Date
    $front = Wait-PictureFront
    $quiet = Wait-PersonQuiet 3 30
    $r = [ordered]@{ at = $t0.ToString('HH:mm:ss'); arm = $Arm.Name; n = $N; front = $front; quiet = $quiet }
    if (Test-Paused $S) { $r.pausedBefore = $true; Invoke-HandBack $S 'before a cycle' }
    if ($front -and $quiet) {
        $run = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Process cmd -Verb RunAs'; background = $true; intent = 'Asking for administrator rights' } 30
        $r.prompted = [bool](Wait-For { Get-AdminPromptCount $S } 30 1000)
        $r.promptAt = (Get-Date).ToString('HH:mm:ss.fff')
        Start-Sleep -Milliseconds 1500
        $r.clicked = Click-Picture 0.08 0.5
        Start-Sleep -Milliseconds 600
        if (Get-AdminPromptCount $S) { $null = Click-Picture 0.08 0.5; Start-Sleep -Milliseconds 400 }
        [RealMore]::Press(0x1B)
        $r.escapeAt = (Get-Date).ToString('HH:mm:ss.fff')
        $r.answered = [bool](Wait-For { -not (Get-AdminPromptCount $S) } 10 1000)
        $back = Send-HandBack $S
        $r.handedBack = Test-HandedBack $back
        if (-not $r.answered) {
            # A prompt left open would make the next cycle's prompt wait behind it.
            $null = Invoke-Guest $S 'Stop-Process -Name consent -Force -ErrorAction SilentlyContinue' 60
        }
    }
    $r.seconds = [int]((Get-Date) - $t0).TotalSeconds
    $reset = Get-GpuReset $t0
    $r.reset = if ($reset) { $reset.ToString('HH:mm:ss') } else { $null }
    Write-Line $cyclesFile $r
    Write-Real ("  {0} #{1}: prompt {2}, answered {3}, back {4}, {5} s{6}" -f $Arm.Name, $N, $r.prompted, $r.answered, $r.handedBack, $r.seconds, $(if ($reset) { "  GPU RESET at $($reset.ToString('HH:mm:ss'))" } else { '' }))
    $reset
}

$arms = @(
    [pscustomobject]@{ Name = 'gpu-dec+enc'; Software = $false; Encode = $true }
    [pscustomobject]@{ Name = 'gpu-dec'; Software = $false; Encode = $false }
    [pscustomobject]@{ Name = 'sw-dec+enc'; Software = $true; Encode = $true }
    [pscustomobject]@{ Name = 'sw-dec'; Software = $true; Encode = $false }
)

try {
    $S.Mcp = Start-Mcp $exe 'GPU reset lab' (Join-Path $Out 'mcp.log')
    Test-AgentMachine $S
    if (-not $S.Ready) { throw 'the disposable machine never got ready' }
    $first = Open-ViewerTimed $S $S.Vm 300 'first-open'
    $null = Wait-For { Test-PictureOnScreen } 20
    $ini = Get-SandboxIni
    if (-not $ini -or -not (Test-Path -LiteralPath $ini)) { throw "the viewer's sandbox ini wasn't found ($ini)" }
    Copy-Item -LiteralPath $ini (Join-Path $Out 'viewer-ini-before.txt')
    Write-Real "viewer: $($first.Result.Text); ini $ini"

    :rounds for ($round = 1; $round -le $Rounds; $round++) {
        $order = if ($round % 2) { $arms } else { $arms[($arms.Count - 1)..0] }
        foreach ($arm in $order) {
            Write-Real "== round $round, arm $($arm.Name)"
            if (-not (Open-Arm $arm $ini)) { Write-Real "   arm $($arm.Name) skipped: its switch isn't proven"; continue }
            for ($n = 1; $n -le $Cycles; $n++) {
                $reset = Invoke-Cycle $arm $n
                if ($reset) {
                    $resets.Add([pscustomobject]@{ Round = $round; Arm = $arm.Name; Cycle = $n; At = $reset })
                    Start-Sleep -Seconds 30
                    $dwm = @(Get-Process dwm -ErrorAction SilentlyContinue)
                    Write-Real "   DWM after the reset: $(if ($dwm.Count) { "running since $($dwm[0].StartTime.ToString('HH:mm:ss'))" } else { 'NOT RUNNING' })"
                    if (-not $dwm.Count) { $stopWhy = 'DWM is not running after a reset'; break rounds }
                    if ($resets.Count -ge $MaxResets) { $stopWhy = "$MaxResets display driver resets"; break rounds }
                    if (-not (Open-Arm $arm $ini)) { Write-Real "   arm $($arm.Name) couldn't be opened again after the reset"; break }
                }
                Start-Sleep -Milliseconds (Get-Random -Minimum 1500 -Maximum 4000)
            }
        }
    }
}
catch { $stopWhy = "stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))"; Write-Real $stopWhy }
finally {
    try { if ($S.Mcp -and (Test-Paused $S)) { Invoke-HandBack $S 'at the end' } } catch { }
    try { Close-Run $S } catch { Write-Real "close: $($_.Exception.Message)" }
    $null = Clear-RealLeftovers
    Start-Sleep -Seconds 2
    Stop-Job $engines -ErrorAction SilentlyContinue; Remove-Job $engines -Force -ErrorAction SilentlyContinue
    $copied = @(Receive-Job $dumps -ErrorAction SilentlyContinue); Remove-Job $dumps -Force -ErrorAction SilentlyContinue
    foreach ($c in $copied) { Write-Real "dump $c" }
    $ev = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $labStart } -ErrorAction SilentlyContinue | Where-Object { $_.Id -eq 4101 -or $_.ProviderName -eq 'nvlddmkm' })
    $ev | Select-Object TimeCreated, Id, ProviderName, @{ n = 'Message'; e = { ($_.Message -split "`n")[0] } } | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $Out 'system-events.json')
    $cy = @(Get-Content -LiteralPath $cyclesFile -ErrorAction SilentlyContinue | ConvertFrom-Json)
    $sum = foreach ($g in ($cy | Group-Object arm)) {
        [pscustomobject]@{ arm = $g.Name; cycles = $g.Count; measured = @($g.Group | Where-Object { $_.prompted -and $_.answered }).Count; resets = @($g.Group | Where-Object reset).Count }
    }
    [ordered]@{ started = $labStart.ToString('o'); ended = (Get-Date).ToString('o'); stop = $stopWhy; resets = $resets; perArm = $sum; driverEvents = $ev.Count } | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $Out 'summary.json')
    Write-Real "== summary"
    $sum | Format-Table -AutoSize | Out-String | Write-Host
    Write-Real "driver events (4101 / nvlddmkm) since the start: $($ev.Count); stop: $(if ($stopWhy) { $stopWhy } else { 'all rounds done' })"
}
