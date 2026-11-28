# Lab 066: is the 60 FPS stream less smooth than in lab 021 because of the capture? One GpuVM disposable copy of a
# template shows tools/latency/motion-target.ps1 with its display at 60 Hz; Moonlight opens it at 60 FPS + V-Sync +
# frame pacing (borderless) and tools/latency/motion-meter.ps1 reads the bar on this screen. Arms, interleaved:
#   wgc          the product today: GpuVM's Sunshine fork capturing through its WGC helper (unfinished-frame check on)
#   wgc-nocheck  the same helper with lab 063's unfinished-frame check off (tools\gpuvm-frame-check-off.txt)
#   ddx          Sunshine's own Desktop Duplication capture (what lab 021 used), set in the copy's sunshine.conf; not
#                in the default arms: on today's virtual display it gives no moving picture (lab 055, first run here)
# Round 0 is one wgc sample with Windows' network panel still open (new copies show it), then it is closed.
# Each arm proves it took effect (the helper's log for its check, no helper for ddx) and the run stops if the first
# sample of an arm has no picture. Only the disposable copy is changed. Takes C:\GpuVM\.lab-lock, leaves nothing.
#   pwsh -NoProfile -File labs/066-capture-sixty/run.ps1 -Rounds 3
param([string]$Template = 'normal-tpl', [int]$Rounds = 3, [double]$Seconds = 20, [int]$MemoryMB = 4096, [int]$Cpu = 4,
    [string[]]$Arms = @('wgc', 'wgc-nocheck'), [switch]$Force, [switch]$SkipLocal)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$here = $PSScriptRoot
$tools = Join-Path $here '..\..\tools\latency'
. (Join-Path $tools 'common.ps1')
. (Join-Path $tools 'input-meter.ps1')
. (Join-Path $tools 'motion-meter.ps1')
$module = Get-Module GpuVM | Select-Object -First 1
$runId = Get-Date -Format 'yyyyMMdd-HHmmss'
$outDir = Join-Path $here 'out'; $null = New-Item -ItemType Directory -Force $outDir
$root = 'C:\GpuVM'; $lock = Join-Path $root '.lab-lock'
$vmName = 'lab066-cap'
$res = [ordered]@{ runId = $runId; template = $Template; memoryMB = $MemoryMB; cpu = $Cpu; arms = $Arms; results = [Collections.Generic.List[object]]::new() }
$sw = [Diagnostics.Stopwatch]::StartNew()
function Log([string]$m) { Write-Host ("[{0,7:n1}s] {1}" -f $sw.Elapsed.TotalSeconds, $m) }
function Get-VideoBounds([IntPtr]$Window, [int]$Width, [int]$Height) {
    $c = [GpuVMInputMeter]::ClientBounds($Window)
    $scale = [math]::Min($c[2] / $Width, $c[3] / $Height)
    $w = [int]($Width * $scale); $h = [int]($Height * $scale)
    [System.Drawing.Rectangle]::new($c[0] + [int](($c[2] - $w) / 2), $c[1] + [int](($c[3] - $h) / 2), $w, $h)
}
function Wait-Port([string]$Ip, [int]$Port, [int]$TimeoutSec) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    while ($t.Elapsed.TotalSeconds -lt $TimeoutSec) {
        try { $c = [Net.Sockets.TcpClient]::new(); if ($c.ConnectAsync($Ip, $Port).Wait(2000) -and $c.Connected) { $c.Dispose(); return [math]::Round($t.Elapsed.TotalSeconds, 1) }; $c.Dispose() } catch {}
        if ((Get-VM -Name $vmName).State -ne 'Running') { throw "$vmName is $((Get-VM -Name $vmName).State)." }
        Start-Sleep 2
    }
    throw "No answer on ${Ip}:$Port after $TimeoutSec s."
}
function Get-GpuPct { [int](& nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits | Select-Object -First 1) }

# Guest side: capture line + check flag, Sunshine restarted only when something changed.
$setArm = {
    param($arm)
    $dir = 'C:\Program Files\Sunshine'
    $conf = "$dir\config\sunshine.conf"; $flag = "$dir\tools\gpuvm-frame-check-off.txt"
    $want = if ($arm -eq 'ddx') { 'ddx' } else { 'wgc' }
    $lines = @(Get-Content -LiteralPath $conf | Where-Object { $_ -notmatch '^\s*capture\s*=' }) + "capture = $want"
    $current = ((Get-Content -LiteralPath $conf | Where-Object { $_ -match '^\s*capture\s*=' }) -replace '^\s*capture\s*=\s*', '') -join ','
    $flagWas = Test-Path $flag
    if ($arm -eq 'wgc-nocheck') { Set-Content $flag 'off' } else { Remove-Item $flag -ErrorAction SilentlyContinue }
    $changed = "$current".Trim() -ne $want
    if ($changed) { [IO.File]::WriteAllLines($conf, [string[]]$lines, [Text.UTF8Encoding]::new($false)) }
    $svc = Get-Service | Where-Object Name -like '*sunshine*' | Select-Object -First 1
    if ($changed -or $flagWas -ne (Test-Path $flag)) { Restart-Service $svc.Name -Force -WarningAction SilentlyContinue }
    [ordered]@{ capture = $want; before = "$current"; flag = (Test-Path $flag); restarted = ($changed -or $flagWas -ne (Test-Path $flag)); guestTime = (Get-Date) }
}
# Guest side, after a sample: what captured it (helper logs created since, Sunshine's capture lines) and the display.
$proof = {
    param([datetime]$since)
    $user = (Get-CimInstance Win32_ComputerSystem).UserName.Split('\')[-1]
    $logs = @(Get-ChildItem "C:\Users\$user\AppData\Roaming\Sunshine\wgc-helper" -Filter *.log -ErrorAction SilentlyContinue | Where-Object CreationTime -ge $since | Sort-Object Name)
    $check = @(); $stats = @(); $fin = 0; $asIs = 0; [long]$waitUs = 0; $maxUs = 0;$created = @($logs | ForEach-Object { $_.CreationTime.ToString('HH:mm:ss.fff') })
    foreach ($f in $logs) {
        foreach ($l in @(Get-Content $f.FullName -ErrorAction SilentlyContinue)) {
            if ($l -match 'unfinished-frame check (on|off)') { $check += $Matches[1] }
            if ($l -match 'finished=(\d+) taken_as_is=(\d+) avg_wait_us=(\d+) max_wait_us=(\d+)') {
                $stats += $l.Trim(); $fin += [int]$Matches[1]; $asIs += [int]$Matches[2]; $waitUs += [long]$Matches[1] * [long]$Matches[3]; $maxUs = [math]::Max($maxUs, [int]$Matches[4])
            }
        }
    }
    $sl = 'C:\Program Files\Sunshine\config\sunshine.log'
    $cap = @(Get-Content $sl -Tail 400 -ErrorAction SilentlyContinue | Where-Object { $_ -match '(?i)duplication|wgc|Windows\.Graphics|capture' } | Select-Object -Last 6)
    $hz = @(Get-CimInstance Win32_VideoController | Where-Object CurrentRefreshRate | ForEach-Object { "$($_.Name)=$($_.CurrentHorizontalResolution)x$($_.CurrentVerticalResolution)@$($_.CurrentRefreshRate)" })
    [ordered]@{ helperLogs = $logs.Count; helperStarts = $created; check = ($check | Select-Object -Unique) -join ','; helperStats = @($stats); unfinished = [ordered]@{ finished = $fin; takenAsIs = $asIs; totalWaitMs = [math]::Round($waitUs / 1000, 1); maxWaitUs = $maxUs }; sunshineCapture = $cap; display = $hz }
}

$freeMB = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB
if ($freeMB -lt $MemoryMB + 1024) { throw "Only $([int]$freeMB) MB free, need $($MemoryMB + 1024)." }
if (Get-VM -Name $vmName -ErrorAction SilentlyContinue) { throw "$vmName already exists." }
$res.hostGpuPctBefore = Assert-LatencyGpuIdle -Force:$Force
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$hostHz = (Get-CimInstance Win32_VideoController | Where-Object CurrentRefreshRate | Select-Object -First 1).CurrentRefreshRate
$res.hostScreen = "$($screen.Width)x$($screen.Height)@$hostHz"

try { $fs = [IO.File]::Open($lock, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read) }
catch [IO.IOException] { throw "The lab lock is held: $(Get-Content $lock -Raw)" }
$fs.Write([Text.Encoding]::UTF8.GetBytes("lab066-capture pid=$PID $(Get-Date -Format o)")); $fs.Close()

$localTarget = $null
try {
    if (-not $SkipLocal) {
        $localTarget = Start-Process powershell.exe -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$(Join-Path $tools 'motion-target.ps1')`"", '-Minutes', '1'
        Start-Sleep 5
        $row = Measure-Motion -Bounds $screen -Fps $hostHz -Seconds 10
        Stop-Process -Id $localTarget.Id -Force -ErrorAction SilentlyContinue; $localTarget = $null
        $row | Add-Member arm 'local' -PassThru | Add-Member round 0 -PassThru | Add-Member fps $hostHz | Out-Null
        $res.results.Add($row)
        Log ("local: {0} upd/s ({1} reads/s) stutter {2} %" -f $row.updatesPerSec, $row.readsPerSec, $row.stutterPct)
    }

    Log 'copy: creating'
    New-GpuVM -Name $vmName -Template $Template -Disposable -Override @{ vm = @{ memoryGB = [int]($MemoryMB / 1024); cpu = @{ count = $Cpu } } } -Confirm:$false | Out-Null
    $vm = Get-LatencyVM -Name $vmName
    Log "copy: address $($vm.Address)"
    $res.sunshineReadySec = Wait-Port $vm.Address 47989 300
    $res.guest = Invoke-Command -VMName $vmName -Credential $vm.Guest {
        $dir = 'C:\Program Files\Sunshine'
        [ordered]@{ sunshine = (Get-Item "$dir\sunshine.exe").VersionInfo.ProductVersion; helper = (Test-Path "$dir\tools\sunshine_wgc_capture.exe")
            conf = @(Get-Content "$dir\config\sunshine.conf" | Where-Object { $_ -match '^\s*(capture|encoder|output_name|adapter_name)\s*=' }); os = (Get-CimInstance Win32_OperatingSystem).BuildNumber }
    }
    Log "guest: $($res.guest | ConvertTo-Json -Compress)"
    if (-not $res.guest.helper) { throw 'The copy has no WGC helper: not the product path.' }

    & (Join-Path $tools 'start-target.ps1') -Name $vmName -Minutes 120 -Script motion-target.ps1 | Write-Host
    $moonlightExe = Join-Path $env:ProgramFiles 'Moonlight Game Streaming\Moonlight.exe'
    $hostIp = (Find-NetRoute -RemoteIPAddress $vm.Address | Where-Object IPAddress | Select-Object -First 1).IPAddress
    $paired = & $module {
        param($a, $c, $m, $h)
        $client = "$env:COMPUTERNAME lab066"
        if (Test-SunshineClientPaired -Address $a -Credential $c -ClientName $client) { return 'already' }
        $pin = '{0:D4}' -f [Security.Cryptography.RandomNumberGenerator]::GetInt32(0, 10000)
        $task = Start-UnelevatedProcess -FilePath $m -ArgumentList @('pair', $a, '--pin', $pin) -KeepTask
        try {
            $deadline = (Get-Date).AddSeconds(60); $sent = $false
            while (-not $sent -and (Get-Date) -lt $deadline) {
                $req = Select-MoonlightPairingRequest -Pending @((Invoke-SunshineApi -Address $a -Credential $c -Path '/api/pin').pairings) -HostAddress $h -ClientName $client
                if ($req) { $null = Invoke-SunshineApi -Address $a -Credential $c -Method POST -Path '/api/pin' -Body @{ pairing_id = [string]$req.id; pin = $pin; name = $client }; $sent = $true } else { Start-Sleep 1 }
            }
            if (-not $sent) { throw 'Moonlight did not ask to pair in 60 s.' }
            $deadline = (Get-Date).AddSeconds(30)
            while (-not (Test-SunshineClientPaired -Address $a -Credential $c -ClientName $client)) { if ((Get-Date) -gt $deadline) { throw 'Sunshine did not record the pairing.' }; Start-Sleep 1 }
            'paired'
        } finally { Remove-UnelevatedTask -TaskName $task; Get-Process Moonlight -ErrorAction SilentlyContinue | Stop-Process -Force }
    } $vm.Address $vm.Sunshine $moonlightExe $hostIp
    Log "Moonlight: $paired"
    Start-Sleep 3

    $reply = & $module { param($n, $c) Set-GuestDisplayResolution -Name $n -Credential $c -Resolution '1920x1080' -Fps 60 } $vmName $vm.Guest | ConvertTo-Json -Compress
    Log "display -> 60 Hz: $reply"
    $res.displaySet = "$reply"
    Start-Sleep 3

    $client = [ordered]@{ app = 'Desktop'; resolution = '1920x1080'; displayMode = 'borderless'; mouse = 'capture'; captureSystemKeys = 'never'; fps = 60; vsync = $true; framePacing = $true }
    $arguments = & $module { param($a, $c) Get-MoonlightStreamArguments -Address $a -Client $c } $vm.Address $client
    $res.arguments = $arguments -join ' '
    # A new copy shows Windows' network panel ("Redes", discovery) over the right ~18 % of the screen, hiding the bar
    # there. Round 0 measures with it; then it is closed and kept from coming back for the arms.
    $dismissFlyout = {
        $k = 'HKLM:\SYSTEM\CurrentControlSet\Control\Network\NewNetworkWindowOff'
        if (-not (Test-Path $k)) { $null = New-Item $k -Force }
        # In the user's session: which window is at the panel's place (right edge), then close its process.
        $code = @'
Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class L066 {
  [StructLayout(LayoutKind.Sequential)] public struct P { public int X, Y; }
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(P p);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid); }'
Add-Type -AssemblyName System.Windows.Forms
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$pt = New-Object L066+P; $pt.X = [int]($b.Width * 0.95); $pt.Y = [int]($b.Height * 0.6)
$h = [L066]::GetAncestor([L066]::WindowFromPoint($pt), 2); $procId = 0; $null = [L066]::GetWindowThreadProcessId($h, [ref]$procId)
$p = Get-Process -Id $procId -ErrorAction SilentlyContinue
$out = "at panel: $($p.ProcessName) pid $procId"
# Explorer hosts it and closes it when it loses focus: Esc, then a click on the target's black area if still there.
$ws = New-Object -ComObject WScript.Shell; $ws.SendKeys('{ESC}'); Start-Sleep 1
$h = [L066]::GetAncestor([L066]::WindowFromPoint($pt), 2); $null = [L066]::GetWindowThreadProcessId($h, [ref]$procId)
$out += "; after Esc: $((Get-Process -Id $procId -ErrorAction SilentlyContinue).ProcessName)"
if ($true) {  # the desktop behind is explorer too, so the name can't tell; the host checks the picture
  [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point ([int]($b.Width * 0.3)), ([int]($b.Height * 0.5))
  Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e);' -Name M -Namespace L066m
  [L066m.M]::mouse_event(2, 0, 0, 0, 0); [L066m.M]::mouse_event(4, 0, 0, 0, 0); Start-Sleep 1
  $h = [L066]::GetAncestor([L066]::WindowFromPoint($pt), 2); $null = [L066]::GetWindowThreadProcessId($h, [ref]$procId)
  $out += "; after click: $((Get-Process -Id $procId -ErrorAction SilentlyContinue).ProcessName)"
}
Set-Content C:\Users\Public\lab066-flyout.txt $out
'@
        [IO.File]::WriteAllText('C:\Users\Public\lab066-flyout.ps1', $code, [Text.UTF8Encoding]::new($true))
        Remove-Item C:\Users\Public\lab066-flyout.txt -ErrorAction SilentlyContinue
        $user = (Get-CimInstance Win32_ComputerSystem).UserName
        $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\Users\Public\lab066-flyout.ps1'
        Register-ScheduledTask -TaskName 'GpuVM-Lab066' -Action $action -Principal (New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited) -Force | Out-Null
        Start-ScheduledTask -TaskName 'GpuVM-Lab066'
        for ($i = 0; $i -lt 30 -and -not (Test-Path C:\Users\Public\lab066-flyout.txt); $i++) { Start-Sleep 1 }
        Unregister-ScheduledTask -TaskName 'GpuVM-Lab066' -Confirm:$false
        $r = Get-Content C:\Users\Public\lab066-flyout.txt -ErrorAction SilentlyContinue
        Remove-Item C:\Users\Public\lab066-flyout.ps1, C:\Users\Public\lab066-flyout.txt -ErrorAction SilentlyContinue
        if ($r) { "$r" } else { 'no answer from the user session' }
    }
    $flyoutPhase = 'before'
    for ($round = 0; $round -le $Rounds; $round++) {
        if ($round -eq 0) { $order = @('wgc') } else {
            if ($flyoutPhase -eq 'before') { $flyoutPhase = Invoke-Command -VMName $vmName -Credential $vm.Guest -ScriptBlock $dismissFlyout; $res.flyoutDismiss = "$flyoutPhase"; Log "flyout: $flyoutPhase"; Start-Sleep 3 }
            $k = ($round - 1) % $Arms.Count
            $order = @($Arms[$k..($Arms.Count - 1)]) + @(if ($k) { $Arms[0..($k - 1)] })
        }
        foreach ($arm in $order) {
            $set = Invoke-Command -VMName $vmName -Credential $vm.Guest -ScriptBlock $setArm -ArgumentList $arm
            if ($set.restarted) { Start-Sleep 3; & $module { param($a, $c) Wait-SunshineReady -Address $a -Credential $c -TimeoutSec 120 } $vm.Address $vm.Sunshine; Start-Sleep 3 }
            $started = Get-Date
            $session = Start-LatencyViewer -Viewer moonlight -Arguments $arguments
            $firstFrameSec = Wait-LatencyViewerFrame $session -Since $started
            $session.Process.Refresh()
            $null = [GpuVMInputMeter]::BringToFront($session.Process.MainWindowHandle)
            Start-Sleep -Milliseconds 500
            $bounds = Get-VideoBounds $session.Process.MainWindowHandle 1920 1080
            $wait = [Diagnostics.Stopwatch]::StartNew(); $pictureSec = -1
            while ($wait.Elapsed.TotalSeconds -lt 60) {
                $probe = Measure-Motion -Bounds $bounds -Fps 60 -Seconds 0.5
                if (-not $probe.PSObject.Properties['error']) { $pictureSec = [math]::Round($firstFrameSec + $wait.Elapsed.TotalSeconds, 1); break }
            }
            Start-Sleep 2
            # The network panel's blue at the right edge of the picture.
            $bmp = [System.Drawing.Bitmap]::new(1, 1); $gr = [System.Drawing.Graphics]::FromImage($bmp)
            $gr.CopyFromScreen($bounds.Left + [int]($bounds.Width * 0.95), $bounds.Top + [int]($bounds.Height * 0.6), 0, 0, [System.Drawing.Size]::new(1, 1))
            $px = $bmp.GetPixel(0, 0); $gr.Dispose(); $bmp.Dispose()
            $flyout = $px.B -gt 120 -and $px.R -lt 60
            $g0 = Get-GpuPct
            $row = Measure-Motion -Bounds $bounds -Fps 60 -Seconds $Seconds
            $g1 = Get-GpuPct
            $p = Invoke-Command -VMName $vmName -Credential $vm.Guest -ScriptBlock $proof -ArgumentList $set.guestTime
            $row | Add-Member arm $arm -PassThru | Add-Member round $round -PassThru | Add-Member fps 60 -PassThru | Add-Member set $set -PassThru |
                Add-Member firstFrameSec $firstFrameSec -PassThru | Add-Member pictureSec $pictureSec -PassThru | Add-Member hostGpuPct @($g0, $g1) -PassThru |
                Add-Member proof $p -PassThru | Add-Member flyout $flyout | Out-Null
            $res.results.Add($row)
            $shot = Join-Path $outDir "$runId-$arm-r$round.png"
            Save-ScreenRegion -Path $shot
            if ($row.PSObject.Properties['error']) { Log "$arm r$round : $($row.error) (picture $pictureSec s, $($row.readsPerSec) reads/s)" }
            else { Log ("{0,-12} r{1}: {2} upd/s sd {3} ms p99 {4} ms stutter {5} % speedCV {6} % reads {7}/s gpu {8}-{9} % picture {10} s | flyout {13} helperLogs {11} check '{12}' waited {14} frames {15} ms max {16} us" -f $arm, $round, $row.updatesPerSec, $row.intervalSdMs, $row.intervalP99Ms, $row.stutterPct, $row.speedCvPct, $row.readsPerSec, $g0, $g1, $pictureSec, $p.helperLogs, $p.check, $flyout, $p.unfinished.finished, $p.unfinished.totalWaitMs, $p.unfinished.maxWaitUs) }
            Stop-LatencyStream $session -VM $vm
            $expect = switch ($arm) { 'ddx' { '' } 'wgc' { 'on' } 'wgc-nocheck' { 'off' } }
            if ($p.check -ne $expect -or ($arm -eq 'ddx' -and $p.helperLogs)) { throw "Arm $arm did not take effect: helper logs $($p.helperLogs), check '$($p.check)' (expected '$expect')." }
            if ($round -ge 1 -and $flyout) { throw 'The network panel is still over the picture after closing it.' }
            if ($round -le 1 -and $pictureSec -lt 0) { throw "No picture from arm $arm on its first sample; stopping before the rest." }
        }
    }
} catch { $res.error = "$_"; Log "FAILED: $_"; try { Save-ScreenRegion -Path (Join-Path $outDir "$runId-failure.png") } catch {} }
finally {
    Stop-LatencyViewers
    if ($localTarget) { Stop-Process -Id $localTarget.Id -Force -ErrorAction SilentlyContinue }
    try { if (Get-VM -Name $vmName -ErrorAction SilentlyContinue) { Stop-VM $vmName -Force -TurnOff -ErrorAction SilentlyContinue; Start-Sleep 3; Remove-GpuVM -Name $vmName -DeleteDisk -Confirm:$false } } catch { $res.cleanupError = "$_" }
    $res.totalSec = [math]::Round($sw.Elapsed.TotalSeconds)
    $res | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $outDir "$runId.json")
    Remove-Item $lock -Force -ErrorAction SilentlyContinue
    Log "done -> out/$runId.json; left behind: vm=$([bool](Get-VM -Name $vmName -ErrorAction SilentlyContinue)) lock=$(Test-Path $lock)"
}
