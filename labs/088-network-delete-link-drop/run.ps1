param(
    [Parameter(Mandatory)] [ValidateSet('gpuvm', 'bare', 'private', 'keep', 'vmswitch')] [string] $Variant,
    [int] $Rounds = 5,
    [int] $Gap = 45,
    [int] $Hold = 5,
    # Stops Intel's PROSet monitoring service for the run and starts it again at the end.
    [switch] $WithoutProset,
    [string] $Results = (Join-Path $PSScriptRoot 'results')
)
# One run: the link watcher in the background, then the networks made and deleted, then the analysis.
$ErrorActionPreference = 'Stop'
$host_dir = Resolve-Path (Join-Path $PSScriptRoot '..\..\app\host')
$tag = "{0}-{1}{2}" -f (Get-Date -Format 'MMdd-HHmmss'), $Variant, ($(if ($WithoutProset) { '-noproset' } else { '' }))
New-Item -ItemType Directory -Force $Results | Out-Null
$watch = Join-Path $Results "$tag-link.csv"
$marks = Join-Path $Results "$tag-marks.csv"
$stop = Join-Path $Results "$tag.stop"
$proset = 'Intel(R) PROSet Monitoring Service'

if ($Variant -ne 'vmswitch') {
    Push-Location $host_dir
    try { cargo test --bin gpuvm-host lab_network_delete_link --no-run 2>&1 | Out-Null } finally { Pop-Location }
}
$watcher = Start-Process pwsh -WindowStyle Hidden -PassThru -ArgumentList @('-NoProfile', '-File', (Join-Path $PSScriptRoot 'watch.ps1'), '-Out', $watch, '-StopFile', $stop)
Start-Sleep -Seconds 10
$stopped = $false
try {
    if ($WithoutProset -and (Get-Service $proset).Status -eq 'Running') {
        Stop-Service $proset; $stopped = $true
        "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()),0,proset-stopped" | Out-File $marks -Append -Encoding utf8
        Start-Sleep -Seconds 10
    }
    if ($Variant -eq 'vmswitch') {
        # The same kind of switch made the Hyper-V way, not through HCN.
        function Write-Mark($r, $w) { "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()),$r,$w" | Out-File $marks -Append -Encoding utf8 }
        for ($r = 1; $r -le $Rounds; $r++) {
            Write-Mark $r 'create'
            New-VMSwitch -Name "Lab088-vms-$r" -SwitchType Internal | Out-Null
            Write-Mark $r 'ready'
            Start-Sleep -Seconds $Hold
            Write-Mark $r 'delete'
            Remove-VMSwitch -Name "Lab088-vms-$r" -Force
            Write-Mark $r 'deleted'
            Start-Sleep -Seconds $Gap
        }
    } else {
        $env:LAB088_VARIANT = $Variant; $env:LAB088_ROUNDS = $Rounds; $env:LAB088_GAP = $Gap; $env:LAB088_HOLD = $Hold; $env:LAB088_MARKS = $marks
        Push-Location $host_dir
        try { cargo test --bin gpuvm-host lab_network_delete_link -- --ignored --nocapture 2>&1 | Out-File (Join-Path $Results "$tag-test.log") -Encoding utf8 }
        finally { Pop-Location }
    }
}
finally {
    if ($stopped) {
        Start-Service $proset
        "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()),0,proset-started" | Out-File $marks -Append -Encoding utf8
    }
    Start-Sleep -Seconds 5
    New-Item -ItemType File $stop | Out-Null
    $watcher.WaitForExit(15000) | Out-Null
    Remove-Item $stop -ErrorAction SilentlyContinue
}
& (Join-Path $PSScriptRoot 'analyze.ps1') -Marks $marks -Link $watch
