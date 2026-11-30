# From inside a guest (through the agent), what a machine on GpuVM's shared network reaches: the host's own addresses
# (each one, on 135/445/5985/2179), the gateway, the LAN router on :80, DNS and the internet. Prints one JSON line.
#   pwsh -NoProfile -File labs/085-wave1-live/shared-probe.ps1 -Name <machine> [-Tag before]
param([Parameter(Mandatory)][string]$Name, [string]$Tag = 'run')
$ErrorActionPreference = 'Stop'
$exe = 'C:\Program Files\GpuVM\gpuvm-host.exe'
$hostIps = @(Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -notmatch '^127\.' -and $_.InterfaceAlias -ne 'vEthernet (GpuVM)' } | ForEach-Object IPAddress)
$gw = (Get-NetIPAddress -AddressFamily IPv4 -InterfaceAlias 'vEthernet (GpuVM)' -ErrorAction SilentlyContinue).IPAddress
$lanIf = Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.InterfaceAlias -notlike 'vEthernet*' -and $_.IPAddress -notmatch '^(127\.|169\.254\.)' } | Select-Object -First 1
$router = (Get-NetRoute -DestinationPrefix 0.0.0.0/0 -InterfaceIndex $lanIf.InterfaceIndex | Select-Object -First 1).NextHop
$targets = [ordered]@{}
foreach ($ip in $hostIps) { foreach ($p in 135, 445, 5985, 2179) { $targets["host $ip`:$p"] = @($ip, $p) } }
foreach ($p in 135, 445, 53) { $targets["gateway $gw`:$p"] = @($gw, $p) }
$targets["router $router`:80"] = @($router, 80)
$targets['internet 1.1.1.1:443'] = @('1.1.1.1', 443)
$lines = foreach ($k in $targets.Keys) { "'$k|' + (t '$($targets[$k][0])' $($targets[$k][1]))" }
$guest = @"
`$ProgressPreference='SilentlyContinue'
function t(`$h, `$p) { try { `$c = [Net.Sockets.TcpClient]::new(); if (`$c.ConnectAsync(`$h, `$p).Wait(2500) -and `$c.Connected) { 'open' } else { 'closed' } } catch { 'closed' } finally { if (`$c) { `$c.Dispose() } } }
$($lines -join "`n")
'ip|' + ((Get-NetIPAddress -AddressFamily IPv4 | Where-Object { `$_.IPAddress -notmatch '^127' }).IPAddress -join ' ')
'dns|' + `$(try { (Resolve-DnsName www.microsoft.com -Server $gw -DnsOnly -ErrorAction Stop | Where-Object IPAddress | Select-Object -First 1).IPAddress } catch { 'failed' })
"@
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($guest))
$p = @{ file = 'WindowsPowerShell\v1.0\powershell.exe'; args = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc); timeoutMs = 120000 } | ConvertTo-Json -Compress
$out = & $exe hcs ask $Name sys.exec $p --timeout 140 2>&1 | Select-Object -Last 1
$j = $out | ConvertFrom-Json
if (-not ($j.ok -and $j.result.ok)) { throw "ask failed: $out" }
$res = [ordered]@{ tag = $Tag; at = (Get-Date -Format o) }
foreach ($l in ("$($j.result.result.stdout)" -split "`r?`n")) { if ($l -match '^(.+?)\|(.*)$') { $res[$Matches[1]] = $Matches[2] } }
$res | ConvertTo-Json -Compress
