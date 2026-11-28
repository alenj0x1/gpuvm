# Lab 079: while one GPU machine runs, a second one sometimes waits ~120 s before it boots (lab 076). Does the way the
# GPU is asked for change that? With machine A running, machine B starts and shuts down again -Trials times for each
# way: an amount per GPU in List mode (GPUVM_LAB_GPU_AMOUNT, read by debug builds) or Windows' Default mode.
#   pwsh -NoProfile -Command "& labs/079-hcs-second-gpu-start/run.ps1 -Ways 'list:65535','list:1','default' -Trials 6"
param([string]$Template = 'agent-tpl', [string[]]$Ways = @('list:65535', 'list:1', 'default'), [int]$Trials = 6, [int]$SlowSec = 40,
    # Without the service's re-request of a GPU a machine is stuck waiting for (GPUVM_LAB_NO_UNSTICK, debug builds).
    [switch]$NoUnstick,
    [string]$Exe = (Join-Path $PSScriptRoot '..\..\app\host\target\debug\gpuvm-host.exe'),
    [string]$Agent = (Join-Path $PSScriptRoot '..\..\guest\agent\dist\gpuvm-agent.exe'))
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = 'C:\GpuVM\.lab079'; $lock = 'C:\GpuVM\.lab-lock'; $task = 'GpuVMLab079Broker'
$runId = Get-Date -Format 'yyyyMMdd-HHmmss'
$outDir = Join-Path $PSScriptRoot 'out'; $null = New-Item -ItemType Directory -Force $outDir
$res = [ordered]@{ runId = $runId; trials = $Trials; slowSec = $SlowSec; ways = [ordered]@{} }
$sw = [Diagnostics.Stopwatch]::StartNew()
function Write-Log([string]$m) { Write-Host ("[{0,6:n1}s] {1}" -f $sw.Elapsed.TotalSeconds, $m) }
function Invoke-Hc([string[]]$A) { $o = (& $Exe hcs @A | Select-Object -Last 1) | ConvertFrom-Json; if (-not $o.ok) { throw "hcs $($A[0]): $($o.error)" }; $o.result }
function Test-AgentUp([string]$Name) { $o = (& $Exe hcs ask $Name sys.info '{}' --timeout 5 | Select-Object -Last 1) | ConvertFrom-Json; [bool]($o.ok -and $o.result.ok) }
function Wait-AgentUp([string]$Name, [int]$Limit) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    while ($t.Elapsed.TotalSeconds -lt $Limit) { if (Test-AgentUp $Name) { return [math]::Round($t.Elapsed.TotalSeconds, 1) }; Start-Sleep -Milliseconds 500 }
    $null
}
function Stop-Machine([string]$Name) {
    $null = & $Exe hcs ask $Name sys.power '{"action":"shutdown"}'
    $t = [Diagnostics.Stopwatch]::StartNew()
    while ((Invoke-Hc @('state', $root, $Name)).state -in 'Running', 'Paused' -and $t.Elapsed.TotalSeconds -lt 120) { Start-Sleep 2 }
    $null = Invoke-Hc @('off', $root, $Name)
}

$Exe = (Resolve-Path $Exe).Path; $Agent = (Resolve-Path $Agent).Path
if ($NoUnstick) { $env:GPUVM_LAB_NO_UNSTICK = '1' } else { Remove-Item Env:GPUVM_LAB_NO_UNSTICK -ErrorAction SilentlyContinue }
$res.unstick = -not $NoUnstick
$tplDir = "C:\GpuVM\.templates\$Template"
$layer = Join-Path $tplDir ((Get-Content (Join-Path $tplDir 'template.json') -Raw | ConvertFrom-Json).layers[-1])
try { $fs = [IO.File]::Open($lock, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read) }
catch [IO.IOException] { throw "The lab lock is held: $(Get-Content $lock -Raw)" }
$fs.Write([Text.Encoding]::UTF8.GetBytes("lab079 pid=$PID $(Get-Date -Format o)")); $fs.Close()
$wasRunning = (Get-Service GpuVM -ErrorAction SilentlyContinue).Status -eq 'Running'
try {
    if ($wasRunning) { Stop-Service GpuVM -Force; Start-Sleep 2 }
    & schtasks.exe /create /tn $task /tr "`"$Exe`" broker" /sc once /st 00:00 /ru SYSTEM /rl HIGHEST /f 2>$null | Out-Null
    & schtasks.exe /run /tn $task | Out-Null
    Start-Sleep 3
    foreach ($n in 'm079a', 'm079b') {
        $null = Invoke-Hc @('create', $root, $n, $layer, '2048', '2', '--gpu', 'nvidia')
        $null = Invoke-Hc @('install-agent', $root, $n, $Agent)
    }
    $null = Invoke-Hc @('start', $root, 'm079a')
    $a = Wait-AgentUp 'm079a' 300
    Write-Log "A up after $a s"
    $res.firstMachineSec = $a
    # Let A finish what it does right after its first boot.
    Start-Sleep 30
    foreach ($way in $Ways) {
        $mode, $amount = $way -split ':'
        $null = Invoke-Hc @('set', $root, 'm079b', '--gpu', $(if ($mode -eq 'default') { 'default' } else { 'nvidia' }))
        $times = [Collections.Generic.List[object]]::new()
        for ($i = 1; $i -le $Trials; $i++) {
            if ($amount) { $env:GPUVM_LAB_GPU_AMOUNT = $amount } else { Remove-Item Env:GPUVM_LAB_GPU_AMOUNT -ErrorAction SilentlyContinue }
            $t = [Diagnostics.Stopwatch]::StartNew()
            $started = Invoke-Hc @('start', $root, 'm079b')
            $startMs = $t.ElapsedMilliseconds
            # The processor time B has run in its first seconds: a machine waiting for its GPU doesn't run at all.
            $runtime = @(for ($s = 0; $s -lt 8; $s++) {
                    $p = (& $Exe hcs props $root 'm079b' | Select-Object -Last 1) | ConvertFrom-Json
                    if ($p.ok) { [math]::Round($p.result.Statistics.Processor.TotalRuntime100ns / 1e7, 2) } else { $null }
                    Start-Sleep -Milliseconds 750
                })
            $up = Wait-AgentUp 'm079b' 240
            $times.Add([ordered]@{ startMs = $startMs; agentSec = $up; gpu = $started.gpu; runtimeSec = $runtime })
            Write-Log "$way trial $i : start $startMs ms, agent $up s, gpu $($started.gpu), cpu s $($runtime -join ' ')"
            Start-Sleep 20
            Stop-Machine 'm079b'
            Start-Sleep 5
        }
        $ups = @($times | ForEach-Object { $_.agentSec })
        $fast = @($ups | Where-Object { $null -ne $_ -and $_ -le $SlowSec } | Sort-Object)
        $res.ways[$way] = [ordered]@{ trials = $times; slow = @($ups | Where-Object { $null -eq $_ -or $_ -gt $SlowSec }).Count
            medianFastSec = $(if ($fast.Count) { $fast[[int][math]::Floor($fast.Count / 2)] } else { $null }) }
        Write-Log "$way : $($res.ways[$way].slow) of $Trials slow"
    }
}
catch { $res.error = "$_"; Write-Log "FAILED: $_" }
finally {
    Remove-Item Env:GPUVM_LAB_GPU_AMOUNT -ErrorAction SilentlyContinue
    foreach ($n in 'm079a', 'm079b') {
        try { $null = Invoke-Hc @('off', $root, $n) } catch { }
        try { $null = Invoke-Hc @('delete', $root, $n) } catch { }
    }
    try { $null = Invoke-Hc @('network-delete') } catch { }
    & schtasks.exe /end /tn $task 2>$null | Out-Null
    Get-CimInstance Win32_Process -Filter "Name='gpuvm-host.exe'" | Where-Object ExecutablePath -eq $Exe | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    & schtasks.exe /delete /tn $task /f 2>$null | Out-Null
    if ($wasRunning) { Start-Service GpuVM }
    if (@(& hcsdiag list 2>$null | Select-String 'gpuvm-m079').Count -eq 0) { Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue }
    $res.totalSec = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    $res | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $outDir "$runId.json")
    Remove-Item $lock -Force -ErrorAction SilentlyContinue
    Write-Log "done -> out/$runId.json"
}
