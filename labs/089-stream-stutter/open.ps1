# Lab 089: opens a machine's viewer from GpuVM's app (its Open button, as the person does) and waits for the picture.
param([Parameter(Mandatory)][string]$Vm, [int]$Seconds = 120)
$ErrorActionPreference = 'Stop'
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Import-Module (Join-Path $repo 'tests\e2e\E2E.psm1') -Force -DisableNameChecking
. (Join-Path $repo 'tests\e2e\suites\40-person-viewer.ps1')
Start-E2ERun (Join-Path ([IO.Path]::GetTempPath()) "gpuvm-lab089-$(Get-Date -Format yyyyMMdd-HHmmss)")
Open-PvFromApp 'lab089' $Vm $Seconds
