# The second screen's Sunshine: config\sunshine-2.conf, which GpuVM's Sunshine reads to start a second one beside it.
# No settings: the file goes, and the main Sunshine stops starting it.
param($settings)
$path = 'C:\Program Files\Sunshine\config\sunshine-2.conf'
if (-not $settings) {
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force; return 'changed' }
    return 'unchanged'
}
$lines = foreach ($key in @($settings.Keys | Sort-Object)) {
    if ($key -notmatch '^[a-z_]{1,40}$' -or "$($settings[$key])" -match '[\r\n]') { throw "Invalid setting for the second screen: $key" }
    "$key = $($settings[$key])"
}
$text = ($lines -join "`r`n") + "`r`n"
if ((Test-Path -LiteralPath $path) -and [IO.File]::ReadAllText($path) -eq $text) { return 'unchanged' }
[IO.File]::WriteAllText($path, $text, (New-Object Text.UTF8Encoding $false))
'changed'
