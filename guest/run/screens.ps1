# How many screens the Virtual Display Driver makes; the device restarts so it reads its settings again.
param($count)
if ($count -notin @(1, 2)) { return $false }
$path = 'C:\VirtualDisplayDriver\vdd_settings.xml'
if (-not (Test-Path -LiteralPath $path)) { return $false }
[xml]$xml = Get-Content -LiteralPath $path -Raw
$node = $xml.SelectSingleNode('//monitors/count')
if (-not $node -or [int]$node.InnerText -eq $count) { return $false }
$node.InnerText = "$count"
$xml.Save($path)
$device = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\MttVDD' }
if (-not $device) { return $false }
$device | Disable-PnpDevice -Confirm:$false
Start-Sleep -Seconds 2
$device | Enable-PnpDevice -Confirm:$false
Start-Sleep -Seconds 6
$true
