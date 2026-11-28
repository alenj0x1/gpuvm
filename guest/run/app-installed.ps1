# The catalog apps found in the machine: each id whose installed file is there.
param($places)
$expand = { param($path) [regex]::Replace($path, '\$\{([^}]+)\}', { param($m) [Environment]::GetEnvironmentVariable($m.Groups[1].Value) }) }
foreach ($id in @($places.Keys)) {
    if (@($places[$id]) | Where-Object { Test-Path -LiteralPath (& $expand $_) }) { [string]$id }
}
