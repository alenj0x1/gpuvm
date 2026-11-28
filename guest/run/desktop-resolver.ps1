# The user's Desktop folder from their registry, unexpanded: SYSTEM's variables would point elsewhere.
param([string]$KeyPath, [string]$ProfilePath)
$key = Get-Item -LiteralPath $KeyPath -ErrorAction SilentlyContinue
$raw = if ($key) { $key.GetValue('Desktop', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) } else { $null }
if (-not $raw) { return (Join-Path $ProfilePath 'Desktop') }
$path = ([string]$raw) -ireplace '%USERPROFILE%', $ProfilePath.Replace('$', '$$')
if ($path -match '%[^%]+%' -or -not [IO.Path]::IsPathRooted($path)) { return (Join-Path $ProfilePath 'Desktop') }
$path
