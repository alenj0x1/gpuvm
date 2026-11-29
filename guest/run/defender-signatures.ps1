# Brings Microsoft Defender's security intelligence up to date while the machine has internet, so copies made from a
# template don't start with old definitions they can't update (isolated copies). Defender is never turned off.
# Right after boot Defender's service may not be ready yet (0x800106BA) or starts its own update (0x80070652, another
# update running): both are waited for, and newer definitions than at the start count as done.
$ErrorActionPreference = 'Stop'
function Get-Definitions { try { Get-MpComputerStatus } catch { $null } }
$start = Get-Definitions
$mp = Join-Path $env:ProgramFiles 'Windows Defender\MpCmdRun.exe'
$problem = $null
$deadline = (Get-Date).AddMinutes(6)
do {
    $problem = $null
    $busy = $false
    if (Test-Path -LiteralPath $mp) {
        $out = (& $mp -SignatureUpdate 2>&1 | Out-String)
        if ($LASTEXITCODE -ne 0) {
            $problem = ($out -split "`r?`n" | Where-Object { $_ -match 'ERROR|hr=' } | Select-Object -Last 1)
            if (-not $problem) { $problem = "MpCmdRun exit $LASTEXITCODE" }
            $busy = $out -match '80070652|800106BA'
        }
    }
    else {
        try { Update-MpSignature -ErrorAction Stop } catch { $problem = $_.Exception.Message; $busy = $_.Exception.HResult -in -2147023278, -2147416390 }
    }
    if (-not $start) { $start = Get-Definitions }
    if ($problem) {
        $now = Get-Definitions
        if ($start -and $now -and $now.AntivirusSignatureLastUpdated -gt $start.AntivirusSignatureLastUpdated) { $problem = $null }
    }
    if (-not $problem -or -not $busy) { break }
    Start-Sleep -Seconds 15
} while ((Get-Date) -lt $deadline)
$status = Get-Definitions
[ordered]@{
    updated     = -not $problem
    before      = if ($start) { $start.AntivirusSignatureVersion } else { $null }
    version     = if ($status) { $status.AntivirusSignatureVersion } else { $null }
    lastUpdated = if ($status -and $status.AntivirusSignatureLastUpdated) { $status.AntivirusSignatureLastUpdated.ToUniversalTime().ToString('o') } else { $null }
    error       = if ($problem) { "$problem".Trim() } else { $null }
}
