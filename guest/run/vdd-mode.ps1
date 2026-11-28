# The Virtual Display Driver starts in the FIRST <resolution> of its settings; read when it starts, so no restart here.
param($w, $h, $hz)
$path = 'C:\VirtualDisplayDriver\vdd_settings.xml'
if (-not (Test-Path -LiteralPath $path)) { return $false }
[xml]$xml = Get-Content -LiteralPath $path -Raw
$list = $xml.SelectSingleNode('//resolutions')
if (-not $list) { return $false }
$first = @($list.SelectNodes('resolution'))[0]
if ($first -and [int]$first.width -eq $w -and [int]$first.height -eq $h -and [int]$first.refresh_rate -eq $hz) { return $false }
foreach ($r in @($list.SelectNodes('resolution'))) { if ([int]$r.width -eq $w -and [int]$r.height -eq $h) { [void]$list.RemoveChild($r) } }
$node = $xml.CreateElement('resolution')
foreach ($pair in @(@('width', $w), @('height', $h), @('refresh_rate', $hz))) {
    $e = $xml.CreateElement($pair[0]); $e.InnerText = "$($pair[1])"; [void]$node.AppendChild($e)
}
[void]$list.PrependChild($node)
$xml.Save($path)
$true
