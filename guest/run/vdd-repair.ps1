# The Virtual Display Driver stopped by Windows (code 43 after a restart of the device): started again, up to twice.
# Returns 'ok' when it was already working, 'repaired' when it works again, or the problem left.
$device = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\MttVDD' } | Select-Object -First 1
if (-not $device) { return 'missing' }
if ($device.Status -eq 'OK') { return 'ok' }
for ($i = 0; $i -lt 2; $i++) {
    $device | Disable-PnpDevice -Confirm:$false -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
    $device | Enable-PnpDevice -Confirm:$false -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 6
    $device = Get-PnpDevice -InstanceId $device.InstanceId -ErrorAction SilentlyContinue
    if ($device.Status -eq 'OK') { return 'repaired' }
}
"$($device.Problem)"
