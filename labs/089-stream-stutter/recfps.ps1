# Lab 089: picks Settings > Captures > Recordings in the app's own page, as the person does (-Rate 60 or picture).
param([ValidateSet('60', 'picture')][string]$Rate = '60')
$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
. (Join-Path $repo 'tests\e2e\suites\55-settings-library.ps1')
Start-E2ERun (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-lab089-$(Get-Date -Format yyyyMMdd-HHmmss)")
if (-not (Open-SlSettings '^(Captures|Capturas)$')) { throw 'Settings > Captures did not open.' }
$want = if ($Rate -eq '60') { '^60 fps$' } else { '^(Like the picture|Como la imagen)$' }
"was: $(Read-SlRadio @('^60 fps$', '^(Like the picture|Como la imagen)$'))"
"picked: $(Select-SlRadio $want)"
