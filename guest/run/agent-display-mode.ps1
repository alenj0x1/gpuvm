# The viewer's display mode, for the agent to keep its own display in.
param($mode)
$key = 'HKLM:\SOFTWARE\GpuVM\Agent'
if (-not (Test-Path $key)) { New-Item -Path $key -Force | Out-Null }
Set-ItemProperty -Path $key -Name StreamMode -Value $mode -Type String
