function Stop-GpuVMAll {
    <#
    .SYNOPSIS
    Shuts down (cleanly, like the Start menu inside Windows) every running VM created with GpuVM, all at once.
    The app runs it when it quits, if "When quitting GpuVM: Shut them down" is chosen.
    #>
    [CmdletBinding()]
    param([int]$TimeoutSec = 180)
    Assert-Admin
    $running = @(Get-VM | Where-Object State -eq 'Running' | Where-Object {
            try { [bool](Get-GpuVMState -Name $_.Name) } catch { $false }
        })
    if (-not $running) { return }
    Write-Step "Shutting down $(($running.Name) -join ', ')"
    foreach ($vm in $running) { $null = Register-GuestUpdateBeforeShutdown -Name $vm.Name }
    foreach ($vm in $running) { Stop-VM -Name $vm.Name -Force -AsJob }
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline -and @($running | Where-Object { (Get-VM -Name $_.Name -ErrorAction SilentlyContinue).State -ne 'Off' }).Count) {
        Clear-GpuVMHcsCache
        Start-Sleep -Seconds 2
    }
    foreach ($vm in $running) { [ordered]@{ name = $vm.Name; state = (Get-VM -Name $vm.Name).State.ToString() } }
}
