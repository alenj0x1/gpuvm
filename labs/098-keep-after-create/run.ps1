#Requires -Version 7.3
<#
.SYNOPSIS
Lab 098: why a disposable machine kept right after it was created can still count as disposable.

.DESCRIPTION
The real layer's R24 path, attempt after attempt: create_disposable through MCP, Keep through the console
(Set-GpuVMDisposable -Keep) at once, write_file, then a watch of the machine's state file. A thread reads
<root>\<name>\gpuvm.json every 20 ms from before the creation and records every change: time, whether "disposable"
is there, and which top-level keys were added or removed. An attempt fails when "disposable" is back after Keep.
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [int]$Attempts = 12,
    [int]$WatchSeconds = 45,
    [string]$Template = 'agent-tpl',
    [string]$Out = (Join-Path $PSScriptRoot "out\$(Get-Date -Format yyyyMMdd-HHmmss)")
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $Real 'Real.psm1') -Force -DisableNameChecking
. (Join-Path $Real 'checks.ps1')
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'
Write-Real "Lab 098 on the installed GpuVM; evidence in $Out"
if (-not (Invoke-Preflight -Template $Template -MemoryGB 4.6)) { exit 2 }
Start-RealRun $Out
$root = (Get-Content (Join-Path $env:ProgramFiles 'GpuVM\gpuvm\profiles\base.json') -Raw | ConvertFrom-Json).vm.root
$hostLog = 'C:\ProgramData\GpuVM\host.log'
$file = Join-Path $Out 'attempts.jsonl'

$watcher = {
    param([string]$Path, [System.Collections.Concurrent.ConcurrentQueue[object]]$Q, [System.Threading.CancellationToken]$Stop)
    $last = $null; $keys = @()
    while (-not $Stop.IsCancellationRequested) {
        try {
            if (Test-Path -LiteralPath $Path) {
                $text = [IO.File]::ReadAllText($Path)
                if ($text -ne $last) {
                    $j = $text | ConvertFrom-Json -AsHashtable
                    $now = @($j.Keys)
                    $Q.Enqueue([ordered]@{ t = (Get-Date).ToString('HH:mm:ss.fff'); disposable = $j.ContainsKey('disposable'); kept = $j.ContainsKey('keptAt'); added = @($now | Where-Object { $keys -notcontains $_ }); removed = @($keys | Where-Object { $now -notcontains $_ }) })
                    $last = $text; $keys = $now
                }
            }
        } catch { $Q.Enqueue([ordered]@{ t = (Get-Date).ToString('HH:mm:ss.fff'); error = "$($_.Exception.Message)" }) }
        Start-Sleep -Milliseconds 20
    }
}

$mcp = Start-Mcp $exe 'Lab 098' (Join-Path $Out 'mcp.log')
$failed = 0; $done = 0
try {
    for ($n = 1; $n -le $Attempts; $n++) {
        $tag = '{0:x6}' -f (Get-Random -Maximum 0xFFFFFF)
        $name = "e2e-rp-$tag"
        $r = [ordered]@{ n = $n; name = $name }
        $q = [System.Collections.Concurrent.ConcurrentQueue[object]]::new()
        $cts = [System.Threading.CancellationTokenSource]::new()
        $job = Start-ThreadJob -ScriptBlock $watcher -ArgumentList (Join-Path $root "$name\gpuvm.json"), $q, $cts.Token
        $logFrom = Get-LogSize $hostLog
        try {
            $c = Invoke-Tool $mcp 'create_disposable' @{ template = $Template; name = $name; memoryGB = 4; task = 'GpuVM lab 098: keep after create' } 600
            $r.created = (Get-Date).ToString('HH:mm:ss.fff'); $r.create = $c.Text
            if ($c.Error) { throw "create_disposable: $($c.Text)" }
            $k = Invoke-GpuVMCli Set-GpuVMDisposable @{ Name = $name; Keep = $true }
            $r.keptAt = (Get-Date).ToString('HH:mm:ss.fff'); $r.keep = ($k | ConvertTo-Json -Compress)
            $w = Invoke-Tool $mcp 'write_file' @{ machine = $name; path = "Desktop\before-$tag.txt"; content = 'before' } 60
            $r.write = $w.Text
            Start-Sleep -Seconds $WatchSeconds
        } finally {
            $cts.Cancel(); $null = $job | Wait-Job -Timeout 5; $job | Remove-Job -Force
            $r.changes = @($q.ToArray())
            $r.hostLog = @(Read-LogFrom $hostLog $logFrom | Select-Object -Last 40)
            $states = @($r.changes | Where-Object { $_.Contains('disposable') })
            $lastState = if ($states.Count) { $states[-1] } else { $null }
            $r.back = [bool]($lastState -and $lastState.disposable -and $r.Contains('keptAt'))
            $r.keptThenBack = @($r.changes | Where-Object { $_.Contains('kept') -and $_.kept }).Count -gt 0 -and $r.back
            ($r | ConvertTo-Json -Compress -Depth 6) | Add-Content $file
            $done++
            if ($r.back) { $failed++ }
            Write-Real ("  #{0}: changes {1}, disposable at the end {2}, kept seen {3}, keep answer {4}" -f $n, $r.changes.Count, $r.back, $r.keptThenBack, $r.keep)
            $rp = @(Get-Machines | Where-Object name -eq $name)
            if ($rp.Count) { $null = Invoke-Tool $mcp 'release_machine' @{ machine = $name } 30; Remove-TestMachine $rp[0] }
        }
    }
} catch {
    Write-Real "stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))"
} finally {
    Stop-Mcp $mcp
    Clear-RealLeftovers
    Write-Real "== $done attempts, $failed with disposable back after Keep"
}
