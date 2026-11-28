# A template update's temporary copy without its own identity (Sunshine's certificate, the agent's logs), and the
# hash of each of GpuVM's components ($keys, paths under C:\) as the new layer will hold them.
param($keys)
$ErrorActionPreference = 'Stop'
# Not the agent: this runs through it (its secret is removed once the copy is off).
$svc = Get-Service -Name 'SunshineService' -ErrorAction SilentlyContinue
if ($svc -and $svc.Status -ne 'Stopped') {
    & sc.exe stop SunshineService | Out-Null
    try { $svc.WaitForStatus('Stopped', '00:00:20') } catch { Stop-Process -Name 'sunshine' -Force -ErrorAction SilentlyContinue }
}
$config = Join-Path $env:ProgramFiles 'Sunshine\config'
$statePath = Join-Path $config 'sunshine_state.json'
if (Test-Path -LiteralPath $statePath) {
    $state = Get-Content -Raw -LiteralPath $statePath | ConvertFrom-Json
    if ($state.PSObject.Properties['root']) { $state.PSObject.Properties.Remove('root') }
    [IO.File]::WriteAllText($statePath, ($state | ConvertTo-Json -Depth 10))
}
foreach ($pem in 'cacert.pem', 'cakey.pem') {
    $path = Join-Path $config "credentials\$pem"
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
}
$agent = Join-Path $env:ProgramData 'GpuVM\Agent'
if (Test-Path -LiteralPath $agent) {
    Get-ChildItem -LiteralPath $agent -Force | Where-Object { $_.Name -like '*.log' -or $_.Name -eq 'staging' } |
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
}
$stamp = [ordered]@{}
foreach ($key in @($keys)) {
    $path = Join-Path "$env:SystemDrive\" $key
    $stamp[$key] = if (Test-Path -LiteralPath $path -PathType Leaf) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash }
}
$stamp
