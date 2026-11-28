function Get-GpuVMPlatform {
    <#
    .SYNOPSIS
    Whether this PC can run GpuVM's machines (the Host Compute Service, on every Windows edition), and whether
    Windows' "Virtual Machine Platform" still has to be turned on (or is waiting for a restart).
    #>
    [CmdletBinding()]
    param()
    $vmp = Get-VirtualMachinePlatformState
    $hcs = [bool](Get-Service vmcompute -ErrorAction SilentlyContinue)
    # A state CIM couldn't read doesn't lock out a PC whose Host Compute Service is there.
    $ready = $hcs -and $vmp -ne 'Disabled'
    [ordered]@{
        backend        = 'hcs'
        platform       = $vmp
        ready          = $ready
        # Turned on, but Windows finishes it at the next restart (the Host Compute Service isn't there yet).
        restartPending = -not $ready -and $vmp -eq 'Enabled' -and -not $hcs
        canEnable      = -not $ready -and $vmp -eq 'Disabled'
    }
}
