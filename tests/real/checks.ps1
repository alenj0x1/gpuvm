# The real layer's checks, in the order one run makes them. Each check has a fixed id: a run that stops early records
# every id it didn't reach as FAIL, so a short run can never look complete.

$script:CheckIds = [ordered]@{
    R01 = 'the installed GpuVM is HEAD''s build'
    R02 = 'the running service and app are the installed programs'
    R03 = 'create_disposable with the GPU gives a machine whose agent answers'
    R04 = 'run works as the standard agent user'
    R05 = 'screenshot shows the machine''s desktop, not a black frame'
    R06 = 'the machine sees the PC''s GPU as a working display adapter'
    R07 = 'Direct3D 11 runs on that GPU (a cleared texture reads back its color)'
    R08 = 'the service''s read answers have the shape of the UI fake''s'
    R09 = 'network: the machine reaches the internet'
    R10 = 'network: the machine can''t reach this PC''s LAN address'
    R11 = 'network: the machine can''t reach the router'
    R12 = 'network: the machine can''t reach the network''s public address'
    R13 = 'network: nothing from the machine arrived at this PC'
    R14 = 'open_viewer: the person sees a live picture'
    R15 = 'the viewer runs in its machine''s own AppContainer at Low integrity'
    R16 = 'person input: a click on the picture takes control from the agent'
    R17 = 'person input: Ctrl+Alt+Shift+A gives the machine back to the agent'
    R18 = 'person input: Ctrl+Alt+Shift+H hides the picture'
    R19 = 'a request while the picture is hidden shows a Windows notification with its text'
    R20 = 'the notification goes when the request ends'
    R21 = 'person input: an administrator prompt in the machine shows GpuVM''s card, and a click on Deny answers it'
    R22 = 'open_viewer brings the picture back in front of the window the person is typing in, which keeps the keyboard'
    R23 = 'destroy removes the disposable, its folder and its disk'
    R24 = 'restore_point_create saves a restore point of a kept machine'
    R25 = 'restore_point_revert, once allowed, keeps how it was as a new point and takes the disk back: the later file is gone, the earlier one is there'
    R26 = 'the kept machine is deleted with its disk'
    R27 = 'nothing the run made is left'
    R98 = 'the viewer''s shortcuts leave no key held in Windows'
    R28 = 'host.log: no unexpected errors during the run'
    R29 = 'app.log: the running GpuVM''s start line is there, and no unexpected errors during the run'
}
. (Join-Path $PSScriptRoot 'checks-guest.ps1')
. (Join-Path $PSScriptRoot 'checks-viewer.ps1')
. (Join-Path $PSScriptRoot 'checks-app.ps1')

# Names this layer gives its machines; leftovers with them are always this layer's.
$script:MinePattern = '^e2e-(gpu|rp)-[0-9a-f]{6}$'
# Disposables earlier test runs left (the old suite's and agents' default names).
$script:OldPattern = '^(agent-tpl|e2e)-[0-9a-f]{6}(-r)?$'
$script:Control = 'took control|tomaste el control|have control|Tienes el control'

function Pass([string]$Id, [bool]$Ok, [string]$Detail = '') { Check $Id $script:CheckIds[$Id] $Ok $Detail }

function Get-Line([string]$Text, [string]$Key) { $m = [regex]::Match($Text, "(?m)^$Key=(.*)$"); if ($m.Success) { $m.Groups[1].Value.Trim() } else { $null } }

function Get-Machines { @(Invoke-GpuVMCli Get-GpuVMOverview | Where-Object { $_.name }) }

# Prints the error lines the app's logs got since the last look, as they come (the run watches them live).
function Show-NewLogErrors($Logs) {
    foreach ($l in $Logs) {
        $size = Get-LogSize $l.Path
        if ($size -le $l.Seen) { continue }
        foreach ($line in (Read-LogFrom $l.Path $l.Seen)) { if (Test-ErrorLine $line) { Write-Real "     $($l.Name): $line" } }
        $l.Seen = $size
    }
}

# Removes a machine this layer made (or an earlier test run left): a disposable is turned off, which deletes it; a kept
# one is deleted with its disk (the console's confirmation box names it and is answered).
function Remove-TestMachine($Vm) {
    if ($Vm.disposable) {
        if ([string]$Vm.state -ne 'Off') { try { $null = Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $Vm.name; Action = 'TurnOff' } } catch { Write-Real "     turning $($Vm.name) off: $($_.Exception.Message)" } }
        $gone = Wait-For { -not @(Get-Machines | Where-Object name -eq $Vm.name).Count } 60 1000
        if (-not $gone) { try { $null = Invoke-GpuVMCli Remove-GpuVMDisposable @{ Name = $Vm.name } } catch { Write-Real "     removing $($Vm.name): $($_.Exception.Message)" } }
    }
    else {
        if ([string]$Vm.state -ne 'Off') { try { $null = Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $Vm.name; Action = 'TurnOff' } } catch { Write-Real "     turning $($Vm.name) off: $($_.Exception.Message)" } }
        try { $null = Invoke-GpuVMCli Remove-GpuVM @{ Name = $Vm.name; DeleteDisk = $true } -Confirms $Vm.name } catch { Write-Real "     deleting $($Vm.name): $($_.Exception.Message)" }
    }
}

# What a run leaves if it stopped halfway: its machines, their folders, the firewall rule of the network check.
function Clear-RealLeftovers([switch]$Old) {
    $removed = @()
    foreach ($vm in @(Get-Machines)) {
        $mine = $vm.name -match $script:MinePattern
        $old = $Old -and $vm.disposable -and $vm.name -match $script:OldPattern
        if (-not ($mine -or $old)) { continue }
        Write-Real "     removing leftover $($vm.name)"
        Remove-TestMachine $vm
        $removed += $vm.name
    }
    $root = Get-MachinesRoot
    foreach ($dir in @(Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue | Where-Object Name -match $script:MinePattern)) {
        if (@(Get-Machines | Where-Object name -eq $dir.Name).Count) { continue }
        Write-Real "     removing leftover folder $($dir.Name)"
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
    }
    Get-NetFirewallRule -DisplayName 'gpuvm-real-*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule -ErrorAction SilentlyContinue
    $removed
}

# In seconds: whether this PC can host a run now. Leftover test machines are removed; anything of the person's that
# is on, or a disposable an agent is using, stops it (they are never touched).
function Invoke-Preflight([string]$Template, [double]$MemoryGB) {
    $fail = [System.Collections.Generic.List[string]]::new()
    $svc = Get-Service GpuVM -ErrorAction SilentlyContinue
    if (-not $svc -or $svc.Status -ne 'Running') { Write-Real "PREFLIGHT  the GpuVM service isn't running ($($svc.Status))"; return $false }
    $held = @(Invoke-GpuVMCli Get-GpuVMAgentClient | Where-Object { $_.machine } | ForEach-Object machine)
    foreach ($vm in @(Get-Machines)) {
        if ($vm.name -match $script:MinePattern) { continue }
        if ($vm.disposable -and $vm.name -match $script:OldPattern -and $held -notcontains $vm.name) { continue }
        if ($vm.disposable -and $held -contains $vm.name) { $fail.Add("an agent is using the disposable $($vm.name)"); continue }
        if ([string]$vm.state -ne 'Off') { $fail.Add("$($vm.name) is $($vm.state); the run doesn't touch the person's machines, and needs them off") }
    }
    if ($fail.Count) { $fail | ForEach-Object { Write-Real "PREFLIGHT  $_" }; return $false }
    $removed = @(Clear-RealLeftovers -Old)
    if ($removed.Count) { Write-Real "PREFLIGHT  removed leftovers of earlier test runs: $($removed -join ', ')" }

    $tpl = Join-Path (Get-MachinesRoot) ".templates\$Template"
    if (-not (Test-Path -LiteralPath (Join-Path $tpl 'template.json'))) { $fail.Add("no template $Template") }
    elseif (Test-Path -LiteralPath (Join-Path $tpl 'update-failed.json')) { $fail.Add("the last update of $Template failed") }
    elseif (Test-Path -LiteralPath (Join-Path $tpl 'updating.json')) { $fail.Add("$Template is being updated") }
    $mem = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB
    if ($mem -lt $MemoryGB) { $fail.Add(("memory: {0:N1} GB free, a run needs {1:N1}" -f $mem, $MemoryGB)) }
    $disk = (@(Invoke-GpuVMCli Get-GpuVMHostInfo))[0].disk
    if ($disk.availableGB -lt 15) { $fail.Add("disk: GpuVM has $($disk.availableGB) GB to give machines, a run needs 15") }
    if (-not (Get-App)) {
        # A person opens GpuVM from the Start menu: started by the Task Scheduler as them, outside this elevated shell.
        $name = 'GpuVM-real-open-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
        Register-ScheduledTask -TaskName $name -Action (New-ScheduledTaskAction -Execute (Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe')) -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries) | Out-Null
        try { Start-ScheduledTask -TaskName $name; $null = Wait-For { Get-App } 30 } finally { Unregister-ScheduledTask -TaskName $name -Confirm:$false }
        if (-not (Get-App)) { $fail.Add("GpuVM's window doesn't open") }
    }
    if ($fail.Count) { $fail | ForEach-Object { Write-Real "PREFLIGHT  $_" }; return $false }
    Write-Real ("PREFLIGHT  ok: {0:N1} GB free, {1} GB of disk for machines, no machine of the person's on" -f $mem, $disk.availableGB)
    $true
}

# ---------- the run

# When the PC's display driver stopped responding since $Since (Windows resets it): the desktop may not draw any more, so
# nothing measured after it says anything about GpuVM.
function Get-GpuReset([datetime]$Since) {
    $e = Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 4101; StartTime = $Since } -MaxEvents 1 -ErrorAction SilentlyContinue
    if ($e) { $e.TimeCreated } else { $null }
}

function Invoke-RealRun([string]$Exe, [string]$Template, [string[]]$Only = @()) {
    $tag = '{0:x6}' -f (Get-Random -Maximum 0xFFFFFF)
    $S = [pscustomobject]@{ GpuReset = $null; Mcp = $null; Vm = "e2e-gpu-$tag"; Rp = "e2e-rp-$tag"; Tag = $tag; Template = $Template; Out = (Get-RealOut); Exe = $Exe; Hidden = $false; ShownAt = [datetime]::MinValue; Expected = [System.Collections.Generic.List[string]]::new(); Restore = [System.Collections.Generic.List[string]]::new(); Settings = [ordered]@{}; Started = (Get-Date) }
    $logs = @(
        [pscustomobject]@{ Name = 'host.log'; Path = 'C:\ProgramData\GpuVM\host.log'; From = 0; Seen = 0 }
        [pscustomobject]@{ Name = 'app.log'; Path = (Join-Path $env:LOCALAPPDATA 'GpuVM\app.log'); From = 0; Seen = 0 }
    )
    foreach ($l in $logs) { $l.From = Get-LogSize $l.Path; $l.Seen = $l.From }
    $S | Add-Member -NotePropertyName Logs -NotePropertyValue $logs
    $steps = [ordered]@{
        'installed app' = { Test-InstalledApp $S }
        'agent machine' = { Test-AgentMachine $S }
        'GPU' = { Test-GuestGpu $S }
        'mock drift' = { Test-MockDrift $S }
        'network' = { Test-Network $S }
        'guest security' = { Test-GuestSecurity $S }
        'games mode' = { Test-GamesMode $S }
        'viewer' = { Test-Viewer $S }
        'agent tools' = { Test-AgentTools $S }
        'person input' = { Test-PersonInput $S }
        'notification' = { Test-Notification $S }
        'admin prompt' = { Test-AdminPrompt $S }
        'time to answer' = { Test-TimeToAnswer $S }
        'picture back' = { Test-PictureBack $S }
        'pages' = { Test-Pages $S }
        'tray' = { Test-Tray $S }
        'destroy' = { Test-Destroy $S }
        'restore point' = { Test-RestorePoint $S }
        'service' = { Test-ServiceStopStart $S }
        'app at the end' = { Test-AppAtEnd $S }
    }
    $S | Add-Member -NotePropertyName Steps -NotePropertyValue ([System.Collections.Generic.List[object]]::new())
    try {
        $S.Mcp = Start-Mcp $Exe 'Real layer' (Join-Path $S.Out 'mcp.log')
        foreach ($name in $steps.Keys) {
            if ($Only.Count -and $name -notin @('installed app', 'agent machine') -and $Only -notcontains $name) { continue }
            $started = Get-Date
            try { & $steps[$name] }
            catch { Write-Real "     step '$name' stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))"; Add-Content -LiteralPath (Join-Path $S.Out 'errors.txt') -Value "$name`: $($_ | Out-String)" }
            Show-NewLogErrors $logs
            $S.Steps.Add([pscustomobject]@{ Step = $name; Seconds = [int]((Get-Date) - $started).TotalSeconds })
            Write-Real ("     {0}: {1:N0} s" -f $name, ((Get-Date) - $started).TotalSeconds)
            if ($name -eq 'agent machine' -and -not $S.Ready) { break }
            $reset = Get-GpuReset $S.Started
            if ($reset) {
                $S.GpuReset = $reset
                Write-Real ("GPU RESET  the PC's display driver stopped responding at {0:HH:mm:ss} and Windows reset it; the run stops here" -f $reset)
                break
            }
        }
    }
    finally {
        Close-Run $S
    }
    Test-Teardown $S
    $S.Steps | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $S.Out 'steps.json')
    if ($S.Restore.Count) { Write-Real "     settings changed and put back: $($S.Restore -join '; ')" }
    # Every id the run didn't reach is a failure (a run of chosen steps marks the others not run).
    $seen = @((Get-RealResults) | ForEach-Object Id)
    foreach ($id in $script:CheckIds.Keys) {
        if ($seen -contains $id) { continue }
        if ($S.GpuReset) { NotRun $id $script:CheckIds[$id] ("not run: the PC's display driver was reset at {0:HH:mm:ss}" -f $S.GpuReset) }
        elseif ($Only.Count) { NotRun $id $script:CheckIds[$id] 'not in the chosen steps' } else { Pass $id $false 'not reached' }
    }
}

function Test-InstalledApp($S) {
    $why = Test-InstalledIsHead
    $rec = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '.installed.json') -ErrorAction SilentlyContinue | ConvertFrom-Json
    Pass R01 (-not $why) $(if ($why) { $why } else { "installed $($rec.at) from $($rec.commit.Substring(0, 8)); gpuvm.exe $($rec.files.'gpuvm.exe'.Substring(0, 12))" })
    $installed = Join-Path $env:ProgramFiles 'GpuVM'
    $svc = Get-CimInstance Win32_Service -Filter "Name = 'GpuVM'"
    $svcPath = (Get-Process -Id $svc.ProcessId -ErrorAction SilentlyContinue).Path
    $app = Get-App
    $appPath = if ($app) { $app.Process.Path } else { $null }
    $since = if ($rec) { ([datetime]$rec.at).ToLocalTime() } else { Get-Date }
    $fresh = $app -and $app.Process.StartTime -ge $since.AddMinutes(-2) -and (Get-Process -Id $svc.ProcessId).StartTime -ge $since.AddMinutes(-2)
    Pass R02 ($svcPath -eq (Join-Path $installed 'gpuvm-host.exe') -and $appPath -eq (Join-Path $installed 'gpuvm.exe') -and $fresh) "service $svcPath, app $appPath, both started after the install: $([bool]$fresh)"
}

function Test-AgentMachine($S) {
    $S | Add-Member -NotePropertyName Ready -NotePropertyValue $false -Force
    $r = Invoke-Tool $S.Mcp 'create_disposable' @{ template = $S.Template; name = $S.Vm; gpu = $true; memoryGB = 4; task = 'GpuVM real layer' } 600
    $created = -not $r.Error -and $r.Text -match "^Created disposable machine $([regex]::Escape($S.Vm))"
    $who = if ($created) { Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; intent = 'Checking who runs commands'; command = 'whoami; ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator); exit 7' } 90 }
    $S.Ready = $created -and $who -and -not $who.TimedOut
    Pass R03 $S.Ready "$($r.Text)"
    if (-not $S.Ready) { return }
    Pass R04 ($who.Text -match '(?m)\\agent\s*$' -and $who.Text -match '(?m)^False\s*$' -and $who.Text -match 'Exit code 7') ($who.Text -replace '\s+', ' ')

    $shot = Invoke-Tool $S.Mcp 'screenshot' @{ machine = $S.Vm; format = 'png' } 60
    $img = @($shot.Images | Where-Object mimeType -eq 'image/png') | Select-Object -First 1
    $p = $null
    if ($img) {
        $ms = [IO.MemoryStream]::new([Convert]::FromBase64String($img.data))
        $bmp = [Drawing.Bitmap]::new($ms)
        $s = [RealWin]::Picture($bmp); $p = [pscustomobject]@{ Dark = $s[0]; Colors = [int]$s[1]; Spread = $s[2]; W = $bmp.Width; H = $bmp.Height }
        Save-Bitmap $bmp 'agent-screenshot'; $bmp.Dispose(); $ms.Dispose()
    }
    Pass R05 (Test-LivePicture $p) $(if ($p) { "{0}x{1}: dark {2:P0}, {3} colors, spread {4:N0}" -f $p.W, $p.H, $p.Dark, $p.Colors, $p.Spread } else { $shot.Text })
}

function Test-GuestGpu($S) {
    $hostGpu = (@(Invoke-GpuVMCli Get-GpuVMHostInfo))[0].gpuName
    $probe = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'guest-gpu.ps1')
    $t = (Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; intent = 'Checking the GPU'; command = $probe; timeoutSeconds = 120 } 150).Text
    Set-Content -LiteralPath (Join-Path $S.Out 'guest-gpu.txt') -Value $t
    $gpu = Get-Line $t 'GPU'; $pnp = Get-Line $t 'PNP'
    $working = $pnp -and @($pnp -split '; ' | Where-Object { $_ -like "$hostGpu (OK,*" }).Count
    Pass R06 ($hostGpu -and $gpu -eq $hostGpu -and $working) "PC: $hostGpu; DXGI: $(Get-Line $t 'ADAPTERS'); devices: $pnp"
    $d3d = Get-Line $t 'D3D'
    $ok = $false
    if ($d3d -match '^([0-9A-F]+),(\d+),(\d+),(\d+),(\d+)$') {
        $level = [Convert]::ToInt32($Matches[1], 16)
        $px = @([int]$Matches[2], [int]$Matches[3], [int]$Matches[4], [int]$Matches[5])
        $ok = $level -ge 0xB000 -and [Math]::Abs($px[0] - 64) -le 1 -and [Math]::Abs($px[1] - 128) -le 1 -and [Math]::Abs($px[2] - 192) -le 1 -and $px[3] -eq 255
    }
    Pass R07 $ok "feature level, pixel read back: $d3d (expected 64,128,192,255 at level B000 or more)"
}

function Test-MockDrift($S) {
    $keys = 'ps:Get-GpuVMOverview', 'ps:Get-GpuVMHome', 'ps:Get-GpuVMHostInfo', 'ps:Get-GpuVMAgentSettings', 'ps:Get-GpuVMPlatform', 'lock_ps:Get-GpuVMLockStatus'
    $parts = foreach ($k in $keys) { '"' + $k + '": ' + (Invoke-GpuVMCli ($k -split ':')[1] -Raw) }
    $file = Join-Path $S.Out 'service-reads.json'
    "{`n" + ($parts -join ",`n") + "`n}" | Set-Content -Encoding utf8 -LiteralPath $file
    $lines = @(& node (Join-Path $PSScriptRoot 'mock-drift.mjs') $file 2>&1 | ForEach-Object { "$_" })
    $code = $LASTEXITCODE
    Pass R08 ($code -eq 0) ($lines -join ' || ')
}

function Test-Network($S) {
    $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Sort-Object RouteMetric | Select-Object -First 1
    $gw = $route.NextHop
    $lan = (Get-NetIPAddress -AddressFamily IPv4 -InterfaceIndex $route.InterfaceIndex -ErrorAction SilentlyContinue | Select-Object -First 1).IPAddress
    $wan = try { (Invoke-RestMethod 'https://api.ipify.org' -TimeoutSec 8).Trim() } catch { $null }
    $isolated = (@(Get-Machines | Where-Object name -eq $S.Vm))[0].options.networkIsolation
    $port = 47000 + (Get-Random -Maximum 900)
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Any, $port)
    $null = New-NetFirewallRule -DisplayName "gpuvm-real-$port" -Direction Inbound -Protocol TCP -LocalPort $port -Action Allow
    $listener.Start()
    try {
        $targets = @(@($lan, $gw, $wan) | Where-Object { $_ })
        # The machine's relay accepts every connection at once and decides afterwards: only an answer proves a path.
        $probe = @"
function Try-Tcp(`$ip, `$p) { `$c = [Net.Sockets.TcpClient]::new(); try { if (-not (`$c.ConnectAsync(`$ip, `$p).Wait(8000) -and `$c.Connected)) { return `$false }; `$s = `$c.GetStream(); `$s.ReadTimeout = 8000; `$b = [Text.Encoding]::ASCII.GetBytes("GET / HTTP/1.0``r``nHost: `$ip``r``n``r``n"); `$s.Write(`$b, 0, `$b.Length); `$s.Read((New-Object byte[] 16), 0, 16) -gt 0 } catch { `$false } finally { `$c.Dispose() } }
"NET=" + (Try-Tcp 'www.msftconnecttest.com' 80)
foreach (`$t in '$($targets -join "','")') { "T_`$(`$t -replace '\.','_')=" + ((Try-Tcp `$t $port) -or (Try-Tcp `$t 80)) }
"@
        $t = (Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; intent = 'Checking the network'; command = $probe; timeoutSeconds = 90 } 120).Text
        Pass R09 ((Get-Line $t 'NET') -eq 'True') "internet: $(Get-Line $t 'NET'); isolation setting: $isolated"
        foreach ($pair in @(@('R10', $lan), @('R11', $gw), @('R12', $wan))) {
            if (-not $pair[1]) { Pass $pair[0] $false 'address not found on this PC'; continue }
            $got = Get-Line $t "T_$($pair[1] -replace '\.', '_')"
            Pass $pair[0] ($got -eq 'False') "$($pair[1]) answered: $got"
        }
        Pass R13 (-not $listener.Pending()) "listener on port $port"
    }
    finally {
        $listener.Stop()
        Remove-NetFirewallRule -DisplayName "gpuvm-real-$port" -ErrorAction SilentlyContinue
    }
}

# open_viewer, timed; the viewer's own logs of this open are kept as evidence (the first open of a new machine takes
# minutes: they show where the time goes).
function Open-ViewerTimed($S, [string]$Machine, [int]$WaitSeconds, [string]$Name) {
    $since = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $r = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $Machine; waitSeconds = $WaitSeconds } ($WaitSeconds + 20)
    $took = [int]$sw.Elapsed.TotalSeconds
    $logs = @(Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA 'Packages\gpuvm.viewer.*\AC\Viewer\logs\Moonlight-*.log') -ErrorAction SilentlyContinue |
        Where-Object { [long]($_.BaseName -replace '\D', '') -ge $since } | Sort-Object Name)
    $i = 0
    foreach ($l in $logs) { $i++; Copy-Item -LiteralPath $l.FullName -Destination (Join-Path $S.Out "$Name-viewer-$i.log") -ErrorAction SilentlyContinue }
    [pscustomobject]@{ Result = $r; Seconds = $took; Launches = $logs.Count }
}

function Test-Viewer($S) {
    # The last 30 s are kept from the start, so Ctrl+Alt+Shift+B has them later.
    $replay = Set-Pref $S 'last 30 s' 'On'
    if ($replay) { Write-Real "     $replay" }
    $timed = Open-ViewerTimed $S $S.Vm 300 'viewer-open'
    $r = $timed.Result; $took = $timed.Seconds
    $seen = Wait-For { Test-PictureOnScreen } 15
    if ($seen) { $S.ShownAt = Get-Date }
    $cover = if (-not $seen) { "; $(Get-PictureCover)" }
    $p = Wait-For { $x = Get-ViewerPicture; if (Test-LivePicture $x) { $x } } 15 1000
    if (-not $p) { $p = Get-ViewerPicture }
    Save-Bitmap $(if ($p) { $p.Bitmap }) 'viewer-open'
    Pass R14 ($r.Text -match 'now sees|already shows' -and $seen -and (Test-LivePicture $p)) ("{0} (in {3} s, {4} viewer start(s)); on screen: {1}; window capture {2}{5}" -f $r.Text, [bool]$seen, $(if ($p) { "{0}x{1} dark {2:P0}, {3} colors, spread {4:N0}" -f $p.W, $p.H, $p.Dark, $p.Colors, $p.Spread } else { 'none' }), $took, $timed.Launches, $cover)
    Test-ViewerLog $S

    $box = try { Invoke-GpuVMCli Get-GpuVMViewerSandbox @{ Name = $S.Vm } | ConvertTo-Json -Compress -Depth 5 } catch { "$($_.Exception.Message)" }
    $v = Get-Viewer
    $ac = if ($v) { [RealToken]::AppContainer($v.Pid) } else { -1 }
    $il = if ($v) { [RealToken]::Integrity($v.Pid) } else { -1 }
    Pass R15 ($box -match 'GpuVM\.Viewer\.[0-9a-fA-F]{8,}' -and $ac -eq 1 -and $il -eq 0x1000) ("sandbox {0}; viewer pid {1}: AppContainer {2}, integrity 0x{3:X}" -f $box, $(if ($v) { $v.Pid }), $ac, $il)
    Test-PausedPicture $S
}

# Without the person's input, the picture is hidden through the title bar's Home (UI Automation) so the steps that
# need it hidden still run.
function Hide-PictureWithoutInput($S) {
    if ($S.Hidden -or -not (Test-PictureOnScreen)) { return }
    $app = Get-App
    $back = Get-AllUnder (Get-Element $app.Main) | Where-Object { try { $_.Current.ClassName -match '\btitlebar-back\b' } catch { $false } } | Select-Object -First 1
    $null = Invoke-Element $back
    $S.Hidden = [bool](Wait-For { -not (Test-PictureOnScreen) } 8)
}

function Test-Notification($S) {
    Hide-PictureWithoutInput $S
    $title = "Real layer notification $($S.Tag)"
    $id = Start-Tool $S.Mcp 'request_approval' @{ machine = $S.Vm; kind = 'other'; title = $title; reason = 'Checks the Windows notification.'; waitSeconds = 60 }
    $toast = Wait-For { @(Get-GpuVMToasts | Where-Object { $_ -match [regex]::Escape($title) }) | Select-Object -First 1 } 10 500
    Pass R19 ($toast -and $toast -match [regex]::Escape($S.Vm) -and $toast -match 'Real layer') "picture hidden: $($S.Hidden); notification: $(if ($toast) { $toast } else { "none of: $((Get-GpuVMToasts) -join ' / ')" })"
    $shown = Wait-For { Test-ToastOnScreen } 5
    $missing = 0
    for ($i = 0; $i -lt 10; $i++) { Start-Sleep -Seconds 1; if (-not (Test-ToastOnScreen)) { $missing++ } }
    Pass R92 ($shown -and -not $missing) "on screen: $([bool]$shown); missing in $missing of 10 samples, one a second"
    # A request stays open at least a minute, whatever the agent asks for.
    $answer = Read-Tool $S.Mcp $id 75
    $gone = Wait-For { -not @(Get-GpuVMToasts | Where-Object { $_ -match [regex]::Escape($title) }).Count } 10 500
    Pass R20 ($toast -and $gone) "request: $($answer.Text)"
}

function Get-AdminPromptCount($S) { @(Invoke-GpuVMCli Get-GpuVMAdminPrompt | Where-Object { $_.name -eq $S.Vm }).Count }

function Find-AdminCard {
    foreach ($w in Get-AppWindows) {
        $root = Get-Element $w.Handle
        $deny = Find-Named $root '^\W*(Deny|Rechazar)\W*$' ([Windows.Automation.ControlType]::Button)
        if (-not $deny -or -not $deny.Current.IsEnabled) { continue }
        if ((Get-Texts $root) -notmatch 'administrator permission|permiso de administrador') { continue }
        return [pscustomobject]@{ Root = $root; Deny = $deny; Window = $w.Handle }
    }
    $null
}

function Test-AdminPrompt($S) {
    Hide-PictureWithoutInput $S
    $raised = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Process cmd -Verb RunAs'; background = $true; intent = 'Asking for administrator rights' } 30
    try {
        $listed = Wait-For { Get-AdminPromptCount $S } 30 1000
        $card = if ($listed) { Wait-For { Find-AdminCard } 30 500 }
        if (-not $card) { Pass R21 $false "prompt listed: $([bool]$listed); no card; run: $($raised.Text)"; return }
        $cardText = Get-Texts $card.Root
        if (-not (Wait-PersonQuiet 5 60)) { NotRun R21 $script:CheckIds['R21'] 'the mouse or keyboard was in use for a minute'; return }
        $pressed = Click-InWindow $card.Deny $card.Window
        $closed = Wait-For { -not (Get-AdminPromptCount $S) -and -not (Find-AdminCard) } 60 1000
        $consent = (Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = '"CONSENT=" + @(Get-Process consent -ErrorAction SilentlyContinue).Count' } 60).Text
        Pass R21 ($pressed -and $closed -and (Get-Line $consent 'CONSENT') -eq '0') "card: $cardText; clicked Deny: $pressed; prompt and card gone: $([bool]$closed); consent.exe in the machine: $(Get-Line $consent 'CONSENT')"
    }
    finally {
        # Left open, the prompt would hold the machine's secure screen: answered on the card through UI Automation.
        if (Get-AdminPromptCount $S) {
            $c = Find-AdminCard
            if ($c) { $null = Invoke-Element $c.Deny; $null = Wait-For { -not (Get-AdminPromptCount $S) } 30 1000 }
        }
    }
}

function Test-Destroy($S) {
    $folder = Join-Path (Get-MachinesRoot) $S.Vm
    $disks = @(Get-ChildItem -LiteralPath $folder -Filter *.vhdx -File -ErrorAction SilentlyContinue | ForEach-Object FullName)
    $m = Measure-Flash 'the agent destroying its machine' { Invoke-Tool $S.Mcp 'destroy' @{ machine = $S.Vm } 60 } 3000
    $r = $m.Result
    $left = Wait-For { @(Get-AppWindows | Where-Object { (Get-Texts (Get-Element $_.Handle)) -match [regex]::Escape($S.Vm) }).Count + @(Get-CimInstance Win32_Process -Filter "Name = 'GpuVMViewer.exe'" | Where-Object { $_.CommandLine -match [regex]::Escape($S.Vm) }).Count -eq 0 } 15 500
    Pass R78 ($m.Ok -and $left) "$($m.Detail); its windows and viewer gone: $([bool]$left)"
    $gone = Wait-For { -not @(Get-Machines | Where-Object name -eq $S.Vm).Count -and -not (Test-Path -LiteralPath $folder) } 120 1000
    $left = @($disks | Where-Object { Test-Path -LiteralPath $_ })
    Pass R23 ($r.Text -match 'being shut down and deleted' -and $gone -and $disks.Count -and -not $left.Count) "$($r.Text); listed or folder left: $(-not $gone); disks before $($disks.Count), left $($left.Count)"
}

function Find-DockAllow([string]$Pattern) {
    foreach ($w in Get-AppWindows) {
        $root = Get-Element $w.Handle
        if ((Get-Texts $root) -notmatch $Pattern) { continue }
        $b = Find-Named $root '^\W*(Allow|Permitir)\W*$' ([Windows.Automation.ControlType]::Button)
        if ($b -and $b.Current.IsEnabled) { return $b }
    }
    $null
}

function Test-RestorePoint($S) {
    $r = Invoke-Tool $S.Mcp 'create_disposable' @{ template = $S.Template; name = $S.Rp; memoryGB = 4; task = 'GpuVM real layer: restore point' } 600
    if ($r.Error -or $r.Text -notmatch "^Created disposable machine $([regex]::Escape($S.Rp))") { Pass R24 $false "create_disposable: $($r.Text)"; return }
    # Restore points need a normal machine: the person keeps this one (the app's Keep, through the console).
    $null = Invoke-GpuVMCli Set-GpuVMDisposable @{ Name = $S.Rp; Keep = $true }
    $w = Invoke-Tool $S.Mcp 'write_file' @{ machine = $S.Rp; path = "Desktop\before-$($S.Tag).txt"; content = 'before' } 60
    $c = Invoke-Tool $S.Mcp 'restore_point_create' @{ machine = $S.Rp; label = "real-$($S.Tag)" } 420
    $points = try { Invoke-GpuVMCli Get-GpuVMRestorePoint @{ Name = $S.Rp } | ConvertTo-Json -Compress -Depth 6 } catch { "$($_.Exception.Message)" }
    Pass R24 (-not $w.Error -and -not $c.Error -and $c.Text -match 'Restore point .* saved' -and $points -match "real-$($S.Tag)") "write_file: $($w.Text); create: $($c.Text); points: $points"
    if ($c.Error) { return }

    $a = Invoke-Tool $S.Mcp 'write_file' @{ machine = $S.Rp; path = "Desktop\after-$($S.Tag).txt"; content = 'after' } 60
    # The person allows the revert on the dock over the picture (through UI Automation: not the input being tested).
    $o = (Open-ViewerTimed $S $S.Rp 300 'viewer-rp').Result
    Test-NoGpuPicture $S
    $pointsOf = { @(try { (Invoke-GpuVMCli Get-GpuVMRestorePoint @{ Name = $S.Rp }).points } catch { }) }
    $n0 = @(& $pointsOf).Count
    $id = Start-Tool $S.Mcp 'restore_point_revert' @{ machine = $S.Rp; point = "real-$($S.Tag)"; reason = "Real layer $($S.Tag)" }
    $allow = Wait-For { Find-DockAllow ([regex]::Escape("real-$($S.Tag)")) } 30 500
    $allowed = $allow -and (Invoke-Element $allow)
    $rv = Read-Tool $S.Mcp $id 420
    $now = @(& $pointsOf)
    $kept = @($now | Where-Object { $_.label -match '^Before going back' }).Count -eq 1 -and $now.Count -eq $n0 + 1
    $after = Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Rp; path = "Desktop\after-$($S.Tag).txt" } 60
    $before = Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Rp; path = "Desktop\before-$($S.Tag).txt" } 60
    Pass R25 ($allowed -and $rv.Text -match 'is back at' -and $kept -and $after.Error -and -not $before.Error -and $before.Text -match 'before') "write after: $($a.Text); viewer: $($o.Text); allowed on the dock: $([bool]$allowed); revert: $($rv.Text); points $n0 -> $($now.Count): $(($now | ForEach-Object label) -join ', '); after.txt: $($after.Text); before.txt: $($before.Text)"
    Remove-RpMachine $S
}

# Closes what the run opened; the kept machine is deleted here (R26), whatever happened before.
function Remove-RpMachine($S) {
    $rp = @(Get-Machines | Where-Object name -eq $S.Rp)
    if (-not $rp.Count) { return }
    if ($S.Mcp -and -not $S.Mcp.Process.HasExited) { $null = Invoke-Tool $S.Mcp 'release_machine' @{ machine = $S.Rp } 30 }
    $folder = Join-Path (Get-MachinesRoot) $S.Rp
    Remove-TestMachine $rp[0]
    $gone = Wait-For { -not @(Get-Machines | Where-Object name -eq $S.Rp).Count -and -not (Test-Path -LiteralPath $folder) } 120 1000
    Pass R26 ([bool]$gone) "machine listed: $([bool]@(Get-Machines | Where-Object name -eq $S.Rp).Count); folder left: $(Test-Path -LiteralPath $folder)"
}

function Close-Run($S) {
    if (Get-App) {
        if ($S.PSObject.Properties['Slider'] -and $S.Slider) { Restore-TimeToAnswer $S }
        Restore-Prefs $S
        if ($S.Settings.Count) { Write-Real "     SETTINGS NOT PUT BACK: $(($S.Settings.GetEnumerator() | ForEach-Object { "$($_.Key) = $(Get-Label $_.Value)" }) -join '; ')" }
        $null = Open-Side '^(Home|Inicio)$'
    }
    if ($S.Mcp -and -not $S.Mcp.Process.HasExited -and $S.Vm -and @(Get-Machines | Where-Object name -eq $S.Vm).Count) { $null = Invoke-Tool $S.Mcp 'destroy' @{ machine = $S.Vm; force = $true } 60 }
    Remove-RpMachine $S
    Stop-Mcp $S.Mcp
}

function Test-Teardown($S) {
    $removed = @(Clear-RealLeftovers)
    # A viewer's command line names the machine's address, not its name: a viewer started during the run is the run's
    # (the preflight leaves none of the person's machines on). The viewer of a machine just deleted gets up to 10 s to quit.
    $runViewers = { @(Get-CimInstance Win32_Process -Filter "Name = 'GpuVMViewer.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CreationDate -ge $S.Started }) }
    $null = Wait-For { -not (& $runViewers).Count } 10 500
    $viewers = & $runViewers
    $mcp = $S.Mcp -and -not $S.Mcp.Process.HasExited
    $rules = @(Get-NetFirewallRule -DisplayName 'gpuvm-real-*' -ErrorAction SilentlyContinue)
    Pass R27 (-not $removed.Count -and -not $viewers.Count -and -not $mcp -and -not $rules.Count) "machines left: $($removed -join ', '); viewers left: $($viewers.Count); MCP server running: $mcp; firewall rules: $($rules.Count)"
    $held = @(Get-HeldAfterCombo)
    Pass R98 (-not $held.Count) "$(if ($held.Count) { $held -join '; ' } else { 'none' })"

    Show-NewLogErrors $S.Logs
    foreach ($pair in @(@('R28', $S.Logs[0]), @('R29', $S.Logs[1]))) {
        $lines = @(Read-LogFrom $pair[1].Path $pair[1].From)
        Set-Content -LiteralPath (Join-Path $S.Out $pair[1].Name) -Value $lines
        # The app also logs plain sentences ("couldn't open the viewer"); WebView2's own message on quitting is not GpuVM's.
        $plain = { param($l) $pair[0] -eq 'R29' -and $l -match "(?i)\bcouldn't\b|\bcan't\b|\bfailed\b" -and $l -notmatch 'window_impl\.cc' }
        $errors = @($lines | Where-Object { (Test-ErrorLine $_) -or (& $plain $_) } | Where-Object { $line = $_; -not @($S.Expected | Where-Object { $line -match $_ }).Count })
        $live = ''
        if ($pair[0] -eq 'R29') {
            # The app logs only what goes wrong: its own start line shows this log is the running GpuVM's.
            $app = Get-App
            $all = @(Read-LogFrom $pair[1].Path 0)
            $start = @($all | Where-Object { $_ -match '^---- GpuVM .* started \(pid (\d+)\)' }) | Select-Object -Last 1
            $live = if ($app -and $start -match "\(pid $($app.Id)\)") { "start line: $start" } else { "running GpuVM $(if ($app) { $app.Id } else { 'none' }), last start line: $start" }
            if (-not ($app -and $start -match "\(pid $($app.Id)\)")) { $errors += $live }
        }
        Pass $pair[0] (-not $errors.Count) $(if ($errors.Count) { $errors -join ' || ' } else { "$($lines.Count) line(s), none an error; $live" })
    }
}
