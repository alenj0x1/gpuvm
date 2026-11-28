# GpuVM's agent installer (its text) run to take the agent's user out; the service stays: it is how GpuVM reaches Windows.
param($code)
& ([scriptblock]::Create($code)) -Uninstall -RemoveUser -KeepService | Select-Object -Last 1
