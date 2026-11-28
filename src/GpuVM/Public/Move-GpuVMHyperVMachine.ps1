function Move-GpuVMHyperVMachine {
    <#
    .SYNOPSIS
    Moves the machines GpuVM made with Hyper-V (before 1.2) to GpuVM's own engine: the same disk, restore points,
    settings and saved password, run by the Host Compute Service. A machine that is on in Hyper-V is left for later.
    The app runs it when it starts.
    .EXAMPLE
    Move-GpuVMHyperVMachine
    #>
    [CmdletBinding(SupportsShouldProcess)]
    param([string]$Name)
    Assert-Admin
    $root = Get-GpuVMDefaultRoot
    if (-not (Test-Path -LiteralPath $root)) { return }
    $folders = @(Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue | Where-Object {
            $_.Name -match '^[\w-]{1,40}$' -and (-not $Name -or $_.Name -eq $Name) -and
            -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -and
            (Test-Path -LiteralPath (Join-Path $_.FullName 'gpuvm.json')) -and -not (Test-Path -LiteralPath (Join-Path $_.FullName 'hcs-machine.json'))
        })
    foreach ($folder in $folders) {
        $state = try { Read-JsonFile (Join-Path $folder.FullName 'gpuvm.json') } catch { $null }
        if (-not $state -or [string]$state['backend'] -ne 'hyperv-gpup') { continue }
        $vmName = $folder.Name
        $result = [ordered]@{ name = $vmName; moved = $false; reason = $null; notes = @() }
        try {
            $hv = Get-HyperVLegacyMachine -Name $vmName
            if ($hv -and $hv.State -ne 'Off') { throw "it is $($hv.State.ToLowerInvariant()) in Hyper-V; shut it down there and open GpuVM again" }
            $vhd = [IO.Path]::GetFullPath([string]$state['vhdPath'])
            $dir = $folder.FullName
            if (-not $vhd.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase)) { throw "its disk ($vhd) isn't in its folder" }
            if (-not (Test-Path -LiteralPath $vhd)) { throw "its disk ($vhd) is missing" }
            if (-not $PSCmdlet.ShouldProcess($vmName, 'Move from Hyper-V to GpuVM''s engine')) { continue }
            Write-Step "Moving '$vmName' from Hyper-V to GpuVM's engine"
            $target = Join-Path $dir 'disk.vhdx'
            $movedDisk = $false
            if ($vhd -ne $target) {
                if (Test-Path -LiteralPath $target) { throw "$target is in the way" }
                [IO.File]::Move($vhd, $target)
                $movedDisk = $true
            }
            try {
                $null = New-HcsMachineFromDisk -Name $vmName -Config $state['config'] -InPlace
                try { $agent = Install-HcsAgent -Name $vmName -Root $root }
                catch {
                    Remove-Item -LiteralPath (Join-Path $dir 'hcs-machine.json') -Force -ErrorAction SilentlyContinue
                    throw
                }
            }
            catch {
                if ($movedDisk) { [IO.File]::Move($target, $vhd) }
                Clear-GpuVMHcsCache
                throw
            }
            Clear-GpuVMHcsCache
            $oldId = if ($hv) { $hv.Id } elseif ($state['agentChannel'] -and $state['agentChannel']['vmId']) { [string]$state['agentChannel']['vmId'] } else { $null }
            $state['statePath'] = Join-Path $dir 'gpuvm.json'
            $state['backend'] = 'hcs'
            $state['vmDir'] = $dir
            $state['vhdPath'] = $target
            $state['agentChannel'] = $agent
            $state['movedFromHyperV'] = (Get-Date).ToString('o')
            Save-GpuVMState $state
            if ($oldId -and $oldId -ne $agent['vmId']) { Remove-GpuVMAgentRegistration -VMId $oldId }
            if ($hv) {
                if ($hv.Disks -gt 1) { $result.notes += 'its shared disks were disconnected; connect them again from GpuVM' }
                try { Remove-HyperVLegacyMachine -Id $hv.Id }
                catch { $result.notes += "Hyper-V still lists it ($($_.Exception.Message)); delete it in Hyper-V Manager, its disk stays with GpuVM" }
            }
            $result.moved = $true
        }
        catch { $result.reason = $_.Exception.Message }
        [pscustomobject]$result
    }
}
