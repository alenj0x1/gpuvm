# Lab 089: starts (or stops) a YouTube video in Edge, maximized, in the machine's signed-in session, with its own
# profile (the person's Edge profile isn't touched). The stream must already be open for the helper to count.
# pwsh -File load.ps1 -Name my-machine [-Stop] [-Url ...]
param([Parameter(Mandatory)][string]$Name, [switch]$Stop, [string]$Url = 'https://www.youtube.com/watch?v=aqz-KE-bpKQ')
$guest = Join-Path $PSScriptRoot 'guest.ps1'
if ($Stop) {
    $script = @'
Unregister-ScheduledTask -TaskName lab089load -Confirm:$false -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object CommandLine -like '*lab089*' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
'stopped'
'@
} else {
    $script = @"
`$user = (Get-CimInstance Win32_ComputerSystem).UserName
`$dir = 'C:\Users\Public\lab089'
New-Item -ItemType Directory -Force `$dir | Out-Null
`$edge = (Get-Item 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe').FullName
`$args = '--no-first-run --start-maximized --autoplay-policy=no-user-gesture-required --user-data-dir=' + `$dir + '\edge "$Url"'
`$a = New-ScheduledTaskAction -Execute `$edge -Argument `$args
`$p = New-ScheduledTaskPrincipal -UserId `$user -LogonType Interactive
Register-ScheduledTask -TaskName lab089load -Action `$a -Principal `$p -Force | Out-Null
Start-ScheduledTask -TaskName lab089load
"started as `$user"
"@
}
& pwsh -File $guest -Name $Name -Script $script -TimeoutSec 60
