# Lab 080: a machine GpuVM 1.1 made with Hyper-V moves to the HCS engine. Builds one the way 1.1 left it (a Hyper-V
# VM named m080, off, its disk in "Virtual Hard Disks\m080.vhdx" on top of a template, a restore point, gpuvm.json with
# backend hyperv-gpup), runs Move-GpuVMHyperVMachine, then starts the machine and waits for its agent.
# Needs the Hyper-V module (only this lab uses it, to make the old machine).
#   pwsh -NoProfile -File labs/080-hyperv-move/run.ps1
param([string]$Template = 'normal-tpl', [string]$Module = 'C:\Program Files\GpuVM\gpuvm\src\GpuVM\GpuVM.psd1')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$name = 'm080'
$outDir = Join-Path $PSScriptRoot 'out'; $null = New-Item -ItemType Directory -Force $outDir
$runId = Get-Date -Format 'yyyyMMdd-HHmmss'
$res = [ordered]@{ runId = $runId; template = $Template }
$sw = [Diagnostics.Stopwatch]::StartNew()
function Write-Log([string]$m) { Write-Host ("[{0,6:n1}s] {1}" -f $sw.Elapsed.TotalSeconds, $m) }

$gpuvm = Import-Module $Module -Force -PassThru
Import-Module Hyper-V -ErrorAction Stop
$root = & $gpuvm { Get-GpuVMDefaultRoot }
$dir = Join-Path $root $name
$tplDir = Join-Path $root ".templates\$Template"
$tpl = Get-Content (Join-Path $tplDir 'template.json') -Raw | ConvertFrom-Json -AsHashtable
$layer = Join-Path $tplDir $tpl['layers'][-1]
try {
    if (Test-Path $dir) { throw "$dir exists from an earlier run; delete it first." }
    # The old machine: a point, then the disk on top of it (as 1.1 made restore points).
    New-Item -ItemType Directory (Join-Path $dir 'Virtual Hard Disks'), (Join-Path $dir 'points') | Out-Null
    $pointId = '20261127-120000-ab12'
    $point = Join-Path $dir "points\$pointId.vhdx"
    $vhd = Join-Path $dir "Virtual Hard Disks\$name.vhdx"
    New-VHD -Path $point -ParentPath $layer -Differencing | Out-Null
    (Get-Item $point).IsReadOnly = $true
    New-VHD -Path $vhd -ParentPath $point -Differencing | Out-Null
    $vm = New-VM -Name $name -Generation 2 -MemoryStartupBytes 2GB -VHDPath $vhd -Path $root
    $oldId = $vm.Id.Guid
    $config = $tpl['config']
    $config['vm']['memoryGB'] = 4
    $state = [ordered]@{ name = $name; backend = 'hyperv-gpup'; profile = 'balanced'; config = $config; vmDir = $dir; vhdPath = $vhd
        gpu = $tpl['gpu']; template = $Template; createdAt = (Get-Date).ToString('o'); toolVersion = '1.1.0'; statePath = (Join-Path $dir 'gpuvm.json')
        streaming = $tpl['streaming']; guest = $tpl['guest']
        restorePoints = @([ordered]@{ id = $pointId; label = 'lab'; createdAt = (Get-Date).ToString('o'); state = [ordered]@{} }) }
    & $gpuvm { param($s) Save-GpuVMState $s } $state
    Write-Log "old machine ready (Hyper-V id $oldId)"

    $moved = @(Move-GpuVMHyperVMachine -Name $name -Confirm:$false)
    $res.move = $moved
    Write-Log "move: $($moved | ConvertTo-Json -Compress)"
    $res.hyperVStillHasIt = [bool](Get-VM -Name $name -ErrorAction SilentlyContinue)
    $res.diskInPlace = Test-Path (Join-Path $dir 'disk.vhdx')
    $res.parentKept = [string](& $gpuvm { param($p) (Get-VHD -Path $p).ParentPath } (Join-Path $dir 'disk.vhdx'))
    $after = Get-Content (Join-Path $dir 'gpuvm.json') -Raw | ConvertFrom-Json -AsHashtable
    $res.backend = $after['backend']
    $res.restorePoints = @($after['restorePoints']).Count
    Write-Log "Hyper-V still lists it: $($res.hyperVStillHasIt); backend $($res.backend); disk.vhdx $($res.diskInPlace); parent $($res.parentKept)"

    $t = [Diagnostics.Stopwatch]::StartNew()
    Invoke-GpuVMPower -Name $name -Action Start | Out-Null
    $info = & $gpuvm { param($n) Wait-GpuVMHcsAgent -Name $n -TimeoutSec 600 } $name
    $res.agentSec = [math]::Round($t.Elapsed.TotalSeconds, 1)
    $res.agentVersion = $info['version']
    Write-Log "agent answered after $($res.agentSec) s (version $($res.agentVersion))"
    $res.pass = $moved[0].moved -and -not $res.hyperVStillHasIt -and $res.diskInPlace -and $res.backend -eq 'hcs' -and $res.restorePoints -eq 1 -and $res.agentSec
}
catch { $res.error = "$_"; Write-Log "FAILED: $_" }
finally {
    try { Invoke-GpuVMPower -Name $name -Action TurnOff | Out-Null } catch { }
    try { Remove-GpuVM -Name $name -DeleteDisk -Confirm:$false | Out-Null } catch { }
    if (Get-VM -Name $name -ErrorAction SilentlyContinue) { Remove-VM -Name $name -Force }
    if (Test-Path $dir) { Get-ChildItem $dir -Recurse -File | ForEach-Object { $_.IsReadOnly = $false }; Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue }
    $res.leftBehind = Test-Path $dir
    $res.totalSec = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    $res | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $outDir "$runId.json")
    Write-Log "pass=$($res['pass']) -> out/$runId.json"
}
