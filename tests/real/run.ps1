#Requires -Version 7.3
<#
.SYNOPSIS
GpuVM's real layer: a short run against the installed app and real Hyper-V machines, for what the fast layers can't
simulate.

.DESCRIPTION
One disposable machine with the PC's GPU serves the agent, GPU, network, viewer, person-input, notification and
administrator-prompt checks; then a second, small machine is kept (made a normal machine) for a real restore point
revert, since a disposable can't have restore points. Everything the run creates is deleted at its end.

The run needs the installed GpuVM to be HEAD's build (tests/real/install.ps1), an elevated shell, the agent
template, ~4.6 GB of free memory (a 4 GB machine and the margin GpuVM keeps) and no machine of the person's on. In five
short moments it sends real mouse and keyboard input; before each it waits up to a minute for the person to leave the
mouse and keyboard alone, and when they don't, those checks are NOTRUN (never a pass) and the layer isn't recorded.

A run with no FAIL and no NOTRUN, on a clean checkout whose app is the installed one, records layer "real" for HEAD in
tests/.layers-pass.json. -Repeat N runs it N times in a row (each run with its own machines); a check that passes in
one run and fails in another is flaky, and any flaky check keeps the layer from being recorded.

.EXAMPLE
pwsh -File tests/real/run.ps1
.EXAMPLE
pwsh -File tests/real/run.ps1 -Repeat 10
.EXAMPLE
pwsh -Command "& tests/real/run.ps1 -Only 'viewer','agent tools'"   # some steps only (never recorded)
#>
param(
    [int]$Repeat = 1,
    [string]$Template = 'agent-tpl',
    [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-real-$(Get-Date -Format yyyyMMdd-HHmmss)"),
    [double]$MemoryGB = 4.6,
    [string[]]$Only = @()
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'Real.psm1') -Force -DisableNameChecking
. (Join-Path $PSScriptRoot 'checks.ps1')

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host 'Run it from an elevated shell: it adds a firewall rule for the network check and confirms deletions.'; exit 2
}
[Diagnostics.Process]::GetCurrentProcess().PriorityClass = 'BelowNormal'
$repo = Get-RepoRoot
$head = (git -C $repo rev-parse HEAD).Trim()
$exe = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'
New-Item -ItemType Directory -Force $Out | Out-Null
Write-Real "Real layer on $($head.Substring(0, 8)), $Repeat run(s); evidence in $Out"

$ready = Invoke-Preflight -Template $Template -MemoryGB $MemoryGB
if (-not $ready) { exit 2 }

# Windows deletes a display driver's watchdog dump seconds after it writes it: each new one is copied into the evidence
# at once, for WinDbg to read later.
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

$runs = [System.Collections.Generic.List[object]]::new()
$total = [Diagnostics.Stopwatch]::StartNew()
for ($i = 1; $i -le $Repeat; $i++) {
    if ($i -gt 1 -and -not (Invoke-Preflight -Template $Template -MemoryGB $MemoryGB)) { Write-Real "Run $i not started: the PC isn't ready for it."; break }
    $dir = Join-Path $Out ('run-{0:D2}' -f $i)
    Start-RealRun $dir
    Write-Real "== run $i of $Repeat"
    $sw = [Diagnostics.Stopwatch]::StartNew(); $startedAt = Get-Date
    Invoke-RealRun -Exe $exe -Template $Template -Only $Only
    $results = @(Get-RealResults | Sort-Object Id)
    $runs.Add([pscustomobject]@{ Run = $i; Seconds = [int]$sw.Elapsed.TotalSeconds; Results = $results })
    $results | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 (Join-Path $dir 'results.json')
    $f = @($results | Where-Object Outcome -eq 'FAIL').Count; $n = @($results | Where-Object Outcome -eq 'NOTRUN').Count
    Write-Real ("== run {0}: {1} passed, {2} failed, {3} not run, {4:N0} s" -f $i, @($results | Where-Object Outcome -eq 'PASS').Count, $f, $n, $sw.Elapsed.TotalSeconds)
    # A reset display driver ends the whole series: no further run puts the GPU under load again.
    if ($reset = Get-GpuReset $startedAt) { Write-Real ("GPU RESET  the display driver was reset at {0:HH:mm:ss}: no further runs" -f $reset); break }
}

$copied = @(Receive-Job $dumps -ErrorAction SilentlyContinue)
Remove-Job $dumps -Force
foreach ($c in $copied) { Write-Real "GPU RESET  the driver's dump was $c into $Out" }

# Totals over every run; a check with both a PASS and a FAIL across the runs is flaky.
$all = @($runs | ForEach-Object { $_.Results })
$passed = @($all | Where-Object Outcome -eq 'PASS').Count
$failed = @($all | Where-Object Outcome -eq 'FAIL').Count
$skipped = @($all | Where-Object Outcome -eq 'NOTRUN').Count
$flakyIds = @($all | Group-Object Id | Where-Object { @($_.Group.Outcome) -contains 'PASS' -and @($_.Group.Outcome) -contains 'FAIL' } | ForEach-Object Name)
$seconds = [int]$total.Elapsed.TotalSeconds

Write-Host "`ncheck  outcome per run"
foreach ($g in ($all | Group-Object Id | Sort-Object Name)) { Write-Host ("{0,-5} {1}  {2}" -f $g.Name, (($g.Group | ForEach-Object { $_.Outcome.Substring(0, 1) }) -join ''), $g.Group[0].Check) }
Write-Host ("`nruns {0} of {1}; checks passed {2}, failed {3}, flaky {4}, not run {5}; {6:N0} min; per run: {7}" -f $runs.Count, $Repeat, $passed, $failed, $flakyIds.Count, $skipped, ($seconds / 60), (($runs | ForEach-Object { "$($_.Seconds) s" }) -join ', '))
if ($flakyIds.Count) { Write-Host "Flaky: $($flakyIds -join ', ')" }

[ordered]@{ commit = $head; at = (Get-Date).ToUniversalTime().ToString('o'); out = $Out; runs = @($runs | ForEach-Object { [ordered]@{ run = $_.Run; seconds = $_.Seconds; failed = @($_.Results | Where-Object Outcome -ne 'PASS' | ForEach-Object { "$($_.Id) $($_.Outcome)" }) } }) } |
    ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $PSScriptRoot '.last-run.json')

$ok = $runs.Count -eq $Repeat -and $passed -gt 0 -and -not $failed -and -not $skipped -and -not $flakyIds.Count
if (-not $ok) { Write-Host 'Not recorded: the layer needs every run complete with no FAIL, NOTRUN or flaky check.'; exit 1 }
$notHead = Test-InstalledIsHead
if ($notHead) { Write-Host "Not recorded: the installed GpuVM isn't HEAD's build ($notHead)."; exit 1 }
if (git -C $repo status --porcelain) { Write-Host 'Not recorded: there are uncommitted changes, so the result belongs to no commit.'; exit 1 }
if ((git -C $repo rev-parse HEAD).Trim() -ne $head) { Write-Host 'Not recorded: HEAD moved during the run.'; exit 1 }

# The same record tests/layers.py writes for the other layers.
$stampPath = Join-Path $repo 'tests\.layers-pass.json'
$stamp = if (Test-Path -LiteralPath $stampPath) { Get-Content -Raw -LiteralPath $stampPath | ConvertFrom-Json -AsHashtable } else { $null }
if (-not $stamp -or $stamp.commit -ne $head) { $stamp = [ordered]@{ commit = $head; layers = [ordered]@{} } }
$stamp.layers['real'] = [ordered]@{ passed = $passed; failed = $failed; flaky = $flakyIds.Count; skipped = $skipped; seconds = $seconds; runs = $Repeat; at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ss+00:00') }
$stamp | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 -LiteralPath $stampPath
Write-Host "Recorded layer real for $head."
exit 0
