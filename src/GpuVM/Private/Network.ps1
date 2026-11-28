# Network isolation is GpuVM's isolated network and the host relay, chosen when an HCS machine starts (Hcs.ps1):
# the guest can reach Moonlight on the host and public addresses, never the LAN, the router or the host's other ports.

function Get-GpuVMNetworkIsolation {
    param([Parameter(Mandatory)][System.Collections.IDictionary]$State)
    # An agent machine is always isolated, whatever its config says.
    if ([string]$State['use'] -eq 'agent') { return $true }
    $network = $State['config']['vm']['network']
    # VMs created before this option are isolated too: only an explicit false turns it off.
    -not ($network -and $network.Contains('isolation') -and $network['isolation'] -eq $false)
}

function Update-GpuVMNetworkIsolation {
    param(
        [Parameter(Mandatory)][string]$Name,
        [System.Collections.IDictionary]$State
    )
    if (-not $State) { $State = Get-GpuVMState -Name $Name }
    Sync-HcsIsolation -Name $Name -State $State
}
