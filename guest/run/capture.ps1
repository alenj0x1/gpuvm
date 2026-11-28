# guest\capture-mode.ps1 (its text in $code): Sunshine as a service with GpuVM's capture helper.
param($code, $restart)
& ([scriptblock]::Create($code)) -Restart:$restart
