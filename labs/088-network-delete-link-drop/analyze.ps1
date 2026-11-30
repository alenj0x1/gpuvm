param(
    [Parameter(Mandatory)] [string] $Marks,
    [Parameter(Mandatory)] [string] $Link,
    [string] $Adapter = 'Ethernet'
)
# Per deletion: did the PC lose its link, its default route or its gateway, how long after the delete and for how
# long, and what Windows logged (the driver's link events, the adapter's removal, a new PnP arrival).
$ErrorActionPreference = 'Stop'
$epoch = [DateTimeOffset]::FromUnixTimeMilliseconds(0)
function ms([datetime] $t) { [long]([DateTimeOffset]$t.ToUniversalTime() - $epoch).TotalMilliseconds }
$ifIndex = (Get-NetAdapter -Name $Adapter).ifIndex
$guid = (Get-NetAdapter -Name $Adapter).InterfaceGuid
$m = Get-Content $Marks | ForEach-Object { $p = $_.Split(','); [pscustomobject]@{ T = [long]$p[0]; Round = [int]$p[1]; What = $p[2] } }
$l = Import-Csv $Link | ForEach-Object { $_.unix_ms = [long]$_.unix_ms; $_ }
$from = [DateTimeOffset]::FromUnixTimeMilliseconds(($m | Measure-Object T -Minimum).Minimum - 5000).LocalDateTime
$sys = Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $from } -ErrorAction SilentlyContinue |
    Where-Object { ($_.ProviderName -eq 'e1dexpress' -and $_.Id -in 27, 32) -or ($_.ProviderName -match 'VmSwitch' -and $_.Id -in 9, 62) }
$wcm = Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-Wcmsvc/Operational'; StartTime = $from; Id = 1027 } -ErrorAction SilentlyContinue |
    Where-Object { $_.Message -match [regex]::Escape($guid.Trim('{}')) }
$deletes = $m | Where-Object What -eq 'delete'
$rows = foreach ($d in $deletes) {
    $next = $m | Where-Object { $_.T -gt $d.T -and $_.What -eq 'create' } | Select-Object -First 1
    $until = if ($next) { $next.T } else { ($m | Measure-Object T -Maximum).Maximum }
    $w = $l | Where-Object { $_.unix_ms -ge $d.T -and $_.unix_ms -lt $until }
    $bad = $w | Where-Object { $_.link -ne 'Up' -or $_.route_if -ne "$ifIndex" -or $_.gateway_answer -ne 'ok' }
    $firstBad = $bad | Select-Object -First 1
    $recovered = if ($firstBad) { $w | Where-Object { $_.unix_ms -gt ($bad | Select-Object -Last 1).unix_ms } | Select-Object -First 1 }
    $down = $sys | Where-Object { $_.Id -eq 27 -and (ms $_.TimeCreated) -ge $d.T -and (ms $_.TimeCreated) -lt $until }
    $removal = $wcm | Where-Object { (ms $_.TimeCreated) -ge $d.T -and (ms $_.TimeCreated) -lt $until }
    $arrivals = @($w.last_arrival | Select-Object -Unique)
    [pscustomobject]@{
        Round = $d.Round
        Dropped = [bool]($firstBad -or $down -or $removal)
        LagS = if ($firstBad) { [math]::Round(($firstBad.unix_ms - $d.T) / 1000, 1) } elseif ($down) { [math]::Round(((ms $down[0].TimeCreated) - $d.T) / 1000, 1) } else { $null }
        OutageS = if ($firstBad -and $recovered) { [math]::Round(($recovered.unix_ms - $firstBad.unix_ms) / 1000, 1) } else { $null }
        LinkDown = @($down).Count
        AdapterRemoved = @($removal).Count
        NewArrival = $arrivals.Count -gt 1
    }
}
$rows | Format-Table -AutoSize | Out-String -Width 200
$n = @($rows).Count; $dropped = @($rows | Where-Object Dropped).Count
"deletions: $n, followed by a drop: $dropped"
$other = $sys | Where-Object { $_.Id -eq 27 } | Where-Object { $t = ms $_.TimeCreated; -not ($deletes | Where-Object { $t -ge $_.T -and $t -lt $_.T + 60000 }) }
"link drops not within 60 s after one of this run's deletions: $(@($other).Count)"
