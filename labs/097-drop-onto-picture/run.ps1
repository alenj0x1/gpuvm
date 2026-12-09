#Requires -Version 7.3
<#
.SYNOPSIS
Lab 097: why a file dragged from Explorer onto the picture sometimes shows "Drop to send" but never gets the drop.

.DESCRIPTION
The real layer's R61 path, attempt after attempt on one disposable machine with the GPU and its viewer in front: the
person's click takes control, the machine goes back to the agent (as after R60), Explorer opens on a new file beside
the picture, and the file is dragged onto it the way R61 drags it. Every move of the drag records, with time, the
foreground window, the window under the target point, the keys Windows holds down and whether the drop area is shown
and taken ("drop-veil over"). An attempt counts as failed when the file never arrives in Desktop\Received.
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [int]$Attempts = 40,
    [string]$Template = 'agent-tpl',
    [string]$Out = (Join-Path $PSScriptRoot "out\$(Get-Date -Format yyyyMMdd-HHmmss)")
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $Real 'Real.psm1') -Force -DisableNameChecking
. (Join-Path $Real 'checks.ps1')
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'
Write-Real "Lab 097 on the installed GpuVM; evidence in $Out"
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
$file = Join-Path $Out 'attempts.jsonl'
$appLog = $logs[1].Path

function Get-Sample([int]$Tx, [int]$Ty, $Zone) {
    $over = if ($Zone) { [bool]$Zone.Root.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ClassNameProperty), 'drop-veil over')) } else { $false }
    [ordered]@{ t = (Get-Date).ToString('HH:mm:ss.fff'); fg = [RealWin]::Foreground(); at = [RealWin]::Describe([RealWin]::RootAt($Tx, $Ty)); held = [RealWin]::Held(); zone = [bool]$Zone; over = $over }
}

function Invoke-Attempt([int]$N) {
    $r = [ordered]@{ n = $N; at = (Get-Date).ToString('HH:mm:ss') }
    $logFrom = Get-LogSize $appLog
    $name = "drop-$tag-$N"
    $path = Join-Path ([IO.Path]::GetTempPath()) "$name.txt"
    [IO.File]::WriteAllText($path, "dropped-$tag-$N")
    if ($pv = Get-Viewer) { $null = [RealWin]::Front([IntPtr]$pv.Handle) }
    $null = Wait-For { Test-PictureOnScreen } 6
    $r.clicked = Click-Picture 0.5 0.5
    Start-Sleep -Milliseconds 800
    Invoke-HandBack $S "before attempt $N"
    $was = @(Get-Explorers | ForEach-Object Handle)
    if ($pv = Get-Viewer) { $null = [RealWin]::Front([IntPtr]$pv.Handle) }
    Start-Process explorer.exe "/select,`"$path`""
    $explorer = Wait-For { Get-Explorers | Where-Object { $was -notcontains $_.Handle } | Select-Object -First 1 } 12
    $samples = [System.Collections.Generic.List[object]]::new()
    $zone = $null; $over = $false
    try {
        if (-not $explorer) { $r.why = 'Explorer didn''t open'; return $r }
        $sb = [Windows.Forms.Screen]::FromHandle((Get-Viewer).Handle).WorkingArea
        $null = [RealMore]::MoveWindow([IntPtr]$explorer.Handle, $sb.X + 20, $sb.Y + 120, [Math]::Min(560, [int]($sb.Width / 2) - 120), [Math]::Min(520, $sb.Height - 200), $true)
        $null = [RealWin]::Front([IntPtr]$explorer.Handle)
        Start-Sleep -Seconds 1
        $item = Wait-For { Find-Named $explorer.Element "^$([regex]::Escape($name))(\.txt)?$" ([Windows.Automation.ControlType]::ListItem) } 8
        if ($item) { Show-Element $item }
        $ir = if ($item) { $item.Current.BoundingRectangle }
        $v = Get-Viewer
        $sx = if ($ir) { [int]($ir.X + [Math]::Min(40, $ir.Width / 4)) } else { 0 }; $sy = if ($ir) { [int]($ir.Y + $ir.Height / 2) } else { 0 }
        $tx = if ($v) { $v.X + [int]($v.W * 0.75) } else { 0 }; $ty = if ($v) { $v.Y + [int]($v.H * 0.55) } else { 0 }
        if (-not ($ir -and $v -and [RealWin]::RootAt($sx, $sy) -eq [IntPtr]$explorer.Handle -and [RealWin]::RootAt($tx, $ty) -eq $v.Handle)) {
            $r.why = "at the file: $([RealWin]::Describe([RealWin]::RootAt($sx, $sy))); at the picture: $([RealWin]::Describe([RealWin]::RootAt($tx, $ty)))"
            return $r
        }
        $r.before = Get-Sample $tx $ty $null
        [RealMore]::Move($sx, $sy); Start-Sleep -Milliseconds 150
        [RealMore]::Down(); Start-Sleep -Milliseconds 150
        for ($i = 1; $i -le 30; $i++) { [RealMore]::Move($sx + ($tx - $sx) * $i / 30, $sy + ($ty - $sy) * $i / 30); Start-Sleep -Milliseconds 25 }
        $deadline = (Get-Date).AddSeconds(5); $k = 0
        while (-not $zone -and (Get-Date) -lt $deadline) { $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60; $zone = Find-Dock 'Drop to send|Soltar para enviar'; if ($k % 3 -eq 0) { $samples.Add((Get-Sample $tx $ty $zone)) } }
        $deadline = (Get-Date).AddSeconds(3)
        while ($zone -and -not $over -and (Get-Date) -lt $deadline) {
            $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60
            $smp = Get-Sample $tx $ty $zone; $samples.Add($smp); $over = $smp.over
        }
        if ($zone -and -not $over) { for ($i = 0; $i -lt 8; $i++) { $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60 }; $samples.Add((Get-Sample $tx $ty $zone)) }
        [RealMore]::Up()
        $r.zone = [bool]$zone; $r.over = $over
        $r.got = [bool](Wait-For { $t = Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\Received\$name.txt" } 30; if ((Get-FileBody $t.Text) -match "dropped-$tag-$N") { $t.Text } } 30 1000)
    }
    finally {
        [RealMore]::Up()
        Close-Explorer $explorer
        Remove-Item -LiteralPath $path -ErrorAction SilentlyContinue
        $r.samples = $samples
        $r.appLog = @(Read-LogFrom $appLog $logFrom)
        if (Test-Paused $S) { Invoke-HandBack $S "after attempt $N" }
    }
    $r
}

$results = [System.Collections.Generic.List[object]]::new()
try {
    $S.Mcp = Start-Mcp $exe 'Drop lab' (Join-Path $Out 'mcp.log')
    Test-AgentMachine $S
    if (-not $S.Ready) { throw 'the disposable machine never got ready' }
    $first = Open-ViewerTimed $S $S.Vm 300 'first-open'
    $null = Wait-For { Test-PictureOnScreen } 20
    Write-Real "viewer: $($first.Result.Text)"
    for ($n = 1; $n -le $Attempts; $n++) {
        $r = Invoke-Attempt $n
        $results.Add($r)
        Add-Content -LiteralPath $file -Value ($r | ConvertTo-Json -Compress -Depth 6)
        $last = if ($r.samples.Count) { $r.samples[-1] } else { $null }
        Write-Real ("  #{0}: zone {1}, taken {2}, arrived {3}{4}{5}" -f $n, $r.zone, $r.over, $r.got, $(if ($r.why) { "; $($r.why)" }), $(if ($last -and -not $r.got) { "; last: fg $($last.fg), at target $($last.at), held '$($last.held)'" }))
        if (Get-GpuReset $S.Started) { Write-Real 'GPU reset: stopping'; break }
        Start-Sleep -Milliseconds (Get-Random -Minimum 1000 -Maximum 3000)
    }
}
catch { Write-Real "stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))" }
finally {
    try { if ($S.Mcp -and (Test-Paused $S)) { Invoke-HandBack $S 'at the end' } } catch { }
    try { Close-Run $S } catch { Write-Real "close: $($_.Exception.Message)" }
    $null = Clear-RealLeftovers
    $failed = @($results | Where-Object { -not $_.why -and -not $_.got })
    Write-Real ("== {0} attempts, {1} measured, {2} without the file" -f $results.Count, @($results | Where-Object { -not $_.why }).Count, $failed.Count)
}
