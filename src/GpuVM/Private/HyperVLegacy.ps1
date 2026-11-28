# Machines GpuVM made with Hyper-V before 1.2, read and removed through Hyper-V's WMI provider (only while they are
# moved to GpuVM's engine: nothing else in GpuVM uses Hyper-V). No answer means Hyper-V isn't there or is off.

$script:HyperVNamespace = 'root\virtualization\v2'

function Get-HyperVLegacyMachine {
    param([Parameter(Mandatory)][string]$Name)
    $vm = try {
        @(Get-CimInstance -Namespace $script:HyperVNamespace -ClassName Msvm_ComputerSystem -Filter "Caption='Virtual Machine'" -ErrorAction Stop |
            Where-Object ElementName -eq $Name)[0]
    }
    catch { $null }
    if (-not $vm) { return $null }
    $state = switch ([int]$vm.EnabledState) { 3 { 'Off' } 2 { 'Running' } 32768 { 'Paused' } 32769 { 'Saved' } default { 'Changing' } }
    $disks = try {
        $settings = Get-CimAssociatedInstance -InputObject $vm -ResultClassName Msvm_VirtualSystemSettingData -ErrorAction Stop |
            Where-Object VirtualSystemType -eq 'Microsoft:Hyper-V:System:Realized' | Select-Object -First 1
        @(Get-CimAssociatedInstance -InputObject $settings -ResultClassName Msvm_StorageAllocationSettingData -ErrorAction Stop | Where-Object ResourceType -eq 31).Count
    }
    catch { 0 }
    [pscustomobject]@{ Name = $Name; Id = ([string]$vm.Name).ToLowerInvariant(); State = $state; Disks = $disks }
}

# Removes the machine's Hyper-V definition only: its disks stay where they are.
function Remove-HyperVLegacyMachine {
    param([Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F-]{36}$')][string]$Id)
    $vm = Get-CimInstance -Namespace $script:HyperVNamespace -ClassName Msvm_ComputerSystem -Filter "Name='$($Id.ToUpperInvariant())'" -ErrorAction Stop
    if (-not $vm) { return }
    if ([int]$vm.EnabledState -ne 3) { throw 'it is not off' }
    $service = Get-CimInstance -Namespace $script:HyperVNamespace -ClassName Msvm_VirtualSystemManagementService -ErrorAction Stop
    $r = Invoke-CimMethod -InputObject $service -MethodName DestroySystem -Arguments @{ AffectedSystem = $vm } -ErrorAction Stop
    if ($r.ReturnValue -eq 4096) {
        $deadline = (Get-Date).AddSeconds(60)
        do {
            Start-Sleep -Milliseconds 250
            $job = Get-CimInstance -InputObject $r.Job
        } while ($job.JobState -lt 7 -and (Get-Date) -lt $deadline)
        if ($job.JobState -ne 7) { throw "Hyper-V couldn't remove it: $($job.ErrorDescription)" }
    }
    elseif ($r.ReturnValue -ne 0) { throw "Hyper-V couldn't remove it (code $($r.ReturnValue))" }
}
