# Holds one set of candidate filters (wfpprobe, dynamic session) while the guest probe and a host self-check run.
#   pwsh -NoProfile -File labs/085-wave1-live/candidate.ps1 -Name <machine> -Tag <arm> -Filters 'layer=accept4,raddr=...;...'
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Tag, [string]$Filters = '')
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$probe = Join-Path $here 'wfpprobe\target\release\wfpprobe.exe'
$log = Join-Path $here "out\probe-$Tag.txt"
$list = @($Filters -split ';' | Where-Object { $_ })
$p = $null
if ($list.Count) {
    $p = Start-Process $probe -ArgumentList (@('200') + $list) -NoNewWindow -PassThru -RedirectStandardOutput $log
    Start-Sleep 2
    Get-Content $log
}
try {
    $lan = (Get-NetIPAddress -AddressFamily IPv4 -InterfaceAlias Ethernet).IPAddress
    $self = foreach ($port in 135, 2179) { $c = [Net.Sockets.TcpClient]::new(); try { "self $lan`:$port " + $(if ($c.ConnectAsync($lan, $port).Wait(2000) -and $c.Connected) { 'open' } else { 'closed' }) } catch { "self $lan`:$port closed" } finally { $c.Dispose() } }
    $self
    pwsh -NoProfile -File (Join-Path $here 'shared-probe.ps1') -Name $Name -Tag $Tag | Tee-Object -Append (Join-Path $here 'out\shared.jsonl')
}
finally { if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
