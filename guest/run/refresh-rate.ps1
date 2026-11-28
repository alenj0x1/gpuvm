# A refresh rate added to the Virtual Display Driver's settings; the device is restarted so it reads them again.
param($hz)
$path = 'C:\VirtualDisplayDriver\vdd_settings.xml'
if (-not (Test-Path -LiteralPath $path)) { return $false }
[xml]$xml = Get-Content -LiteralPath $path -Raw
$rates = @($xml.SelectNodes('//g_refresh_rate'))
if (-not $rates.Count -or "$hz" -in @($rates | ForEach-Object { $_.InnerText.Trim() })) { return $false }
$node = $xml.CreateElement('g_refresh_rate')
$node.InnerText = "$hz"
[void]$rates[0].ParentNode.AppendChild($node)
$xml.Save($path)
$device = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\MttVDD' }
if (-not $device) { return $false }
$device | Disable-PnpDevice -Confirm:$false
Start-Sleep -Seconds 2
$device | Enable-PnpDevice -Confirm:$false
Start-Sleep -Seconds 6
$true
