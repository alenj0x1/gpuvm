# An imported machine's own streaming identity: Sunshine makes a new certificate, with GpuVM's web credentials.
param($user, $password)
$dir = Join-Path $env:ProgramFiles 'Sunshine'
$exe = Join-Path $dir 'sunshine.exe'
if (-not (Test-Path $exe)) { return 'no-sunshine' }
Get-Service SunshineService -ErrorAction SilentlyContinue | Stop-Service -Force -ErrorAction SilentlyContinue -WarningAction SilentlyContinue
Get-Process sunshine -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
$config = Join-Path $dir 'config'
$statePath = Join-Path $config 'sunshine_state.json'
if (Test-Path $statePath) {
    $state = Get-Content -Raw $statePath | ConvertFrom-Json
    if ($state -and $state.PSObject.Properties['root']) { $state.PSObject.Properties.Remove('root') }
    # Without a byte order mark: Sunshine's JSON reader doesn't take one.
    [IO.File]::WriteAllText($statePath, ($state | ConvertTo-Json -Depth 10))
}
foreach ($pem in 'cacert.pem', 'cakey.pem') { Remove-Item (Join-Path $config "credentials\$pem") -Force -ErrorAction SilentlyContinue }
Push-Location $dir
try { & $exe --creds $user $password | Out-Null } finally { Pop-Location }
'ok'
