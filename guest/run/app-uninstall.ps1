# One catalog app removed with its own uninstaller, found in Windows' list of programs.
param($entry, $runAsUser)
$ErrorActionPreference = 'Stop'
$expand = { param($path) [regex]::Replace($path, '\$\{([^}]+)\}', { param($m) [Environment]::GetEnvironmentVariable($m.Groups[1].Value) }) }
$places = @($entry['installed'] | ForEach-Object { & $expand $_ })
$isInstalled = { [bool]($places | Where-Object { Test-Path -LiteralPath $_ }) }
if (-not (& $isInstalled)) { return @{ status = 'absent' } }

$match = $entry['uninstall']['match']
$keys = @(
    @{ path = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'; machine = $true }
    @{ path = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'; machine = $true }
    @{ path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'; machine = $false }
    @{ path = 'Registry::HKEY_USERS\*\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'; machine = $false }
)
$found = foreach ($key in $keys) {
    Get-ItemProperty -Path $key.path -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -match $match -and ($_.UninstallString -or $_.QuietUninstallString) } |
        ForEach-Object { @{ item = $_; machine = $key.machine } }
}
# A bundle's own parts (SystemComponent = 1) are hidden from the list; the visible entry removes them all.
$pick = @($found | Sort-Object { [int]($_.item.SystemComponent -eq 1) }) | Select-Object -First 1
if (-not $pick) { return @{ status = 'failed'; detail = 'Windows has no uninstaller registered for it' } }
$item = $pick.item

$split = {
    param([string]$line)
    $line = $line.Trim()
    if ($line -match '^"([^"]+)"\s*(.*)$') { return @($Matches[1], $Matches[2]) }
    if ($line -match '^(.+?\.exe)\s*(.*)$') { return @($Matches[1], $Matches[2]) }
    @($line, '')
}
$quiet = [string]$item.QuietUninstallString
$line = [string]$item.UninstallString
if ($quiet) {
    $file, $arguments = & $split $quiet
}
elseif ($line -match '(?i)msiexec' -and ($line + ' ' + $item.PSChildName) -match '(\{[0-9A-Fa-f-]{36}\})') {
    $file = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    $arguments = "/x $($Matches[1]) /qn /norestart"
}
else {
    $file, $arguments = & $split $line
    $arguments = (@($arguments) + @($entry['uninstall']['args']) | Where-Object { $_ }) -join ' '
}
if (-not (Test-Path -LiteralPath $file)) { return @{ status = 'failed'; detail = "its uninstaller isn't there ($file)" } }

# A per-user entry can be written by the user's own programs: it runs as that user, never elevated.
if ($entry['asUser'] -or -not $pick.machine -or $entry['uninstall']['interactive']) {
    $run = & ([scriptblock]::Create($runAsUser)) $file @($arguments)
    if ($run['error']) { return @{ status = 'failed'; detail = $run['error'] } }
    $finished = $run['finished']
    $exitCode = $run['code']
}
else {
    $process = if ($arguments) { Start-Process -FilePath $file -ArgumentList $arguments -PassThru } else { Start-Process -FilePath $file -PassThru }
    $finished = $process.WaitForExit(600000)
    $exitCode = $process.ExitCode
}
if (-not $finished) { return @{ status = 'failed'; detail = 'the uninstaller didn''t finish in 10 minutes' } }
# NSIS and Inno uninstallers copy themselves to TEMP and return at once; the files go a moment later.
for ($i = 0; $i -lt 90 -and (& $isInstalled); $i++) { Start-Sleep -Seconds 2 }
@{ status = if (& $isInstalled) { 'failed' } else { 'uninstalled' }; detail = "code $exitCode" }
