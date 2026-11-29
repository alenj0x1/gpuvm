# Brings Microsoft Defender's security intelligence up to date while the machine has internet, so copies made from a
# template don't start with old definitions they can't update (isolated copies). Defender is never turned off.
$ErrorActionPreference = 'Stop'
$before = try { (Get-MpComputerStatus).AntivirusSignatureVersion } catch { $null }
$problem = $null
try { Update-MpSignature -ErrorAction Stop } catch { $problem = $_.Exception.Message }
if ($problem) {
    $mp = Join-Path $env:ProgramFiles 'Windows Defender\MpCmdRun.exe'
    if (Test-Path -LiteralPath $mp) {
        $null = & $mp -SignatureUpdate 2>&1
        if ($LASTEXITCODE -eq 0) { $problem = $null } else { $problem = "$problem (MpCmdRun exit $LASTEXITCODE)" }
    }
}
$status = try { Get-MpComputerStatus } catch { $null }
[ordered]@{
    updated     = -not $problem
    before      = $before
    version     = if ($status) { $status.AntivirusSignatureVersion } else { $null }
    lastUpdated = if ($status -and $status.AntivirusSignatureLastUpdated) { $status.AntivirusSignatureLastUpdated.ToUniversalTime().ToString('o') } else { $null }
    error       = $problem
}
