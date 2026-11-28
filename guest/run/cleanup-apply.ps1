param($code, $level)
. ([scriptblock]::Create($code))
# Only primitive values go back to the host.
Invoke-GpuVMCleanup -Level $level | ForEach-Object { [ordered]@{ name = [string]$_.name; ok = [bool]$_.ok; detail = [string]$_.detail } }
