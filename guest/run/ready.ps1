# Whether Windows finished its first-time setup: $true, $false, or 'agent' when the agent signs in before it ran.
$path = 'C:\GpuVM\setup.done.json'
# The first-time setup runs at the first sign-in of the machine's own account: with `agent` signing in, it never will.
$console = [string](Get-CimInstance Win32_ComputerSystem).UserName
if (-not (Test-Path $path) -and $console -like '*\agent') { return 'agent' }
if (-not (Test-Path $path)) { return $false }
$done = Get-Content -Raw $path | ConvertFrom-Json
if ($done.PSObject.Properties['rebootPending'] -and -not $done.rebootPending) { return $true }
(Get-CimInstance Win32_OperatingSystem).LastBootUpTime -gt (Get-Item $path).LastWriteTime
