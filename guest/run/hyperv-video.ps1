# Without the Hyper-V display, an agent machine's console session has no display until a viewer connects.
$devices = @(Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object FriendlyName -like '*Hyper-V*')
if (-not $devices) { return 'not-found' }
$off = @($devices | Where-Object Status -ne 'OK')
if (-not $off) { return 'ok' }
$off | Enable-PnpDevice -Confirm:$false -ErrorAction Stop
'enabled'
