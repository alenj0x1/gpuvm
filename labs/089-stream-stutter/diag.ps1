# Lab 089: the machine's WGC helper and Sunshine logs, Sunshine's config, displays, GPU engines and busiest processes,
# into -Out. Run elevated.
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Out)
$guest = Join-Path $PSScriptRoot 'guest.ps1'
$script = @'
$u = (Get-CimInstance Win32_ComputerSystem).UserName.Split('\')[-1]
"== user $u"
$h = Get-ChildItem "C:\Users\$u\AppData\Roaming\Sunshine\wgc-helper\*.log" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Desc | Select-Object -First 3
foreach ($f in $h) {
  "== helper $($f.Name) $($f.Length) $($f.LastWriteTime)"
  Get-Content $f.FullName | Select-String 'capture diagnostics|copy wait|unfinished frames|handed over|error|warn|fail' | Select-Object -Last 120 | ForEach-Object { $_.Line }
}
$cfg = 'C:\Program Files\Sunshine\config'
"== conf"; Get-Content "$cfg\sunshine.conf" -ErrorAction SilentlyContinue
"== sunshine log"
Get-Content "$cfg\sunshine.log" -ErrorAction SilentlyContinue | Select-String 'Error|Warn|encoder|Encoder|colorspace|Color|range|nvenc|amf|qsv|Creating encoder|fps|IDR|Requesting' | Select-Object -Last 150 | ForEach-Object { $_.Line }
"== displays"
Get-PnpDevice -Class Display | Format-Table Status, FriendlyName -AutoSize | Out-String -Width 200
Get-CimInstance Win32_VideoController | Select-Object Name, CurrentHorizontalResolution, CurrentVerticalResolution, CurrentRefreshRate, CurrentBitsPerPixel | Format-Table -AutoSize | Out-String -Width 200
"== gpu engines"
try { (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction Stop).CounterSamples | Where-Object CookedValue -gt 1 | Sort-Object CookedValue -Desc | Select-Object -First 15 InstanceName, CookedValue | Format-Table -AutoSize | Out-String -Width 250 } catch { "counter: $_" }
"== procs"
Get-Process | Sort-Object CPU -Desc | Select-Object -First 12 Name, Id, CPU, WS | Format-Table -AutoSize | Out-String -Width 200
'@
& pwsh -File $guest -Name $Name -Script $script -TimeoutSec 120 *> $Out
"done" | Out-File "$Out.done"
