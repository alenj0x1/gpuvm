# A shared disk inside the machine: online, with a drive letter, and for games a SteamLibrary that Steam knows.
param($label, $purpose)
$ErrorActionPreference = 'Stop'
# Disconnecting takes the disk offline, and Windows remembers it: bring it back. Only data disks can be offline.
Get-Disk | Where-Object IsOffline | ForEach-Object { Set-Disk -Number $_.Number -IsOffline $false -ErrorAction SilentlyContinue }
$volume = $null
for ($i = 0; $i -lt 30 -and -not $volume; $i++) {
    $volume = Get-Volume -FileSystemLabel $label -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $volume) { Start-Sleep -Seconds 1 }
}
if (-not $volume) { return @{ status = 'missing' } }
$letter = [string]$volume.DriveLetter
if (-not $letter -or $letter -eq [char]0) {
    $used = @(Get-Volume | Where-Object DriveLetter | ForEach-Object { [string]$_.DriveLetter }) + @(Get-PSDrive -PSProvider FileSystem | ForEach-Object Name)
    # Windows PowerShell 5.1 runs this: no 'G'..'Z' ranges.
    $letter = [string](@([char[]](71..90) | ForEach-Object { [string]$_ } | Where-Object { $_ -notin $used }) | Select-Object -First 1)
    $partition = Get-Partition | Where-Object { $_.AccessPaths -contains $volume.Path } | Select-Object -First 1
    Set-Partition -DiskNumber $partition.DiskNumber -PartitionNumber $partition.PartitionNumber -NewDriveLetter $letter
}
$result = @{ status = 'ready'; letter = $letter; steam = 'none' }
if ($purpose -ne 'games') { return $result }

$library = "${letter}:\SteamLibrary"
# Another VM wrote this disk: a SteamLibrary or steamapps that is a link would have Steam's service work elsewhere.
foreach ($path in $library, "$library\steamapps") {
    $item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
    if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $result.steam = 'link'; return $result }
}
New-Item -ItemType Directory -Path $library -Force | Out-Null
$vdf = Join-Path ${env:ProgramFiles(x86)} 'Steam\steamapps\libraryfolders.vdf'
if (-not (Test-Path -LiteralPath $vdf)) { return $result }
$escaped = $library.Replace('\', '\\')
# Windows PowerShell 5.1 reads a UTF-8 file without BOM as ANSI; libraries with accents would be mangled.
$utf8 = [Text.UTF8Encoding]::new($false)
$text = [IO.File]::ReadAllText($vdf, $utf8)
if ($text.Contains("`"$escaped`"")) { $result.steam = 'registered'; return $result }
# Steam rewrites the file when it exits: an open Steam is closed first, and a game in progress means nothing is touched.
$steamExe = Join-Path ${env:ProgramFiles(x86)} 'Steam\steam.exe'
$runAsUser = {
    param($arguments)
    $user = (Get-CimInstance Win32_ComputerSystem).UserName
    if (-not $user) { return }
    $task = "GpuVM-Steam-$([guid]::NewGuid().ToString('n'))"
    $action = New-ScheduledTaskAction -Execute $steamExe -Argument $arguments
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Force | Out-Null
    try { Start-ScheduledTask -TaskName $task; Start-Sleep -Seconds 2 }
    finally { Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue }
}
$wasOpen = [bool](Get-Process steam -ErrorAction SilentlyContinue)
if ($wasOpen) {
    & $runAsUser '-shutdown'
    for ($i = 0; $i -lt 60 -and (Get-Process steam -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Seconds 1 }
    if (Get-Process steam -ErrorAction SilentlyContinue) { $result.steam = 'running'; return $result }
    $text = [IO.File]::ReadAllText($vdf, $utf8)
    if ($text.Contains("`"$escaped`"")) { & $runAsUser '-silent'; $result.steam = 'registered'; return $result }
}
$next = (@([regex]::Matches($text, '(?m)^\t"(\d+)"\s*$') | ForEach-Object { [int]$_.Groups[1].Value }) | Measure-Object -Maximum).Maximum + 1
$id = [string](Get-Random -Minimum 1000000000 -Maximum 2147483647)
$entry = "`t`"$next`"`n`t{`n`t`t`"path`"`t`t`"$escaped`"`n`t`t`"label`"`t`t`"`"`n`t`t`"contentid`"`t`t`"$id`"`n`t`t`"totalsize`"`t`t`"0`"`n" +
    "`t`t`"update_clean_bytes_tally`"`t`t`"0`"`n`t`t`"time_last_update_verified`"`t`t`"0`"`n`t`t`"apps`"`n`t`t{`n`t`t}`n`t}`n"
$end = $text.LastIndexOf('}')
Copy-Item -LiteralPath $vdf -Destination "$vdf.gpuvm.bak" -Force
# UTF-8 without BOM, as Steam writes it.
[IO.File]::WriteAllText($vdf, $text.Substring(0, $end) + $entry + $text.Substring($end), $utf8)
if ($wasOpen) { & $runAsUser '-silent' }
$result.steam = 'registered'
$result
