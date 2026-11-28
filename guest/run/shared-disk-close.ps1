# A shared disk taken offline before it leaves the machine: $false while a program has files open on it.
param($label)
$volume = Get-Volume -FileSystemLabel $label -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $volume) { return $true }
$partition = Get-Partition | Where-Object { $_.AccessPaths -contains $volume.Path } | Select-Object -First 1
# Offline flushes and closes the volume; it fails while a program has files open on it.
try { Set-Disk -Number $partition.DiskNumber -IsOffline $true -ErrorAction Stop; $true } catch { $false }
