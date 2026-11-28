# Disks only grow: shrinking would cut the guest's partition. The guest extends C: itself on its next start.
function Expand-GpuVMDisk {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][int]$SizeGB
    )
    $vhd = Get-VHD -Path $Path
    $target = [uint64]$SizeGB * 1GB
    if ($target -lt $vhd.Size) {
        Write-Warning "The disk is already $([math]::Round($vhd.Size / 1GB)) GB; a disk can't be shrunk."
        return
    }
    if ($target -eq $vhd.Size) { return }
    if ($vhd.VhdType -eq 'Differencing') { throw 'The disk of a machine created from a template is the same size as the template and can''t be enlarged.' }
    $script:DiskCache = $null
    $owner = Get-VMDiskUsage | Where-Object { $_.Path -eq $Path } | Select-Object -First 1
    $budget = Get-GpuVMDiskBudget -Root $Path -VMName $(if ($owner) { $owner.VM })
    if ($SizeGB -gt $budget['maxGB']) {
        throw "There's no room for a $SizeGB GB disk: $($budget['drive']) has $([math]::Floor($budget['freeGB'])) GB free and $([math]::Ceiling($budget['promisedGB'])) GB are already set aside for other machines' disks. $($budget['maxGB']) GB at most."
    }
    if ($vhd.VhdType -eq 'Fixed') {
        $free = (Get-Volume -DriveLetter (Split-Path $Path -Qualifier).TrimEnd(':')).SizeRemaining
        $needed = $target - $vhd.Size
        if ($needed + 10GB -gt $free) {
            throw "There's no room to enlarge the disk: $([math]::Ceiling($needed / 1GB)) GB are needed and $([math]::Floor($free / 1GB)) GB are free."
        }
    }
    Write-Step "Enlarging the disk to $SizeGB GB"
    Resize-VHD -Path $Path -SizeBytes $target
}

function Sync-GpuVMDriverFiles {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][System.Collections.IDictionary]$State
    )
    $vm = Get-VM -Name $Name -ErrorAction Stop
    if ($vm.State -ne 'Off') { throw "Turn off the VM '$Name' before syncing the driver." }
    $gpu = Get-HostGpu -Match $State['config']['gpu']['match'] | Select-Object -First 1
    if (-not $gpu) { throw "The GPU '$($State['config']['gpu']['match'])' wasn't found on the host." }

    Write-Step "Reading the files of driver $($gpu.DriverVersion) for $($gpu.Name)"
    $fileSet = Get-GpuDriverFileSet -PnpDeviceId $gpu.PnpDeviceId -DriverVersion $gpu.DriverVersion
    $vhd = (Get-VMHardDiskDrive -VMName $Name | Select-Object -First 1).Path
    Invoke-WithMountedWindows -Path $vhd -ScriptBlock {
        param($root)
        $result = Copy-GpuDriverToWindows -FileSet $fileSet -WindowsRoot $root
        Write-Step "Driver copied: $($result.Folders) DriverStore folders and $($result.Files) files"
    }
    $gpu
}

# What every new machine's Windows gets before its first boot (unattended install, GpuVM's guest scripts and the
# GPU driver).
function Initialize-NewGuestWindows {
    param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)]$Context, [Parameter(Mandatory)]$FileSet)
    Write-Step 'Preparing the unattended install and the guest scripts'
    $panther = Join-Path $root 'Windows\Panther'
    New-Item -ItemType Directory -Path $panther -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $panther 'unattend.xml') -Value $Context.UnattendXml -Encoding utf8

    $guestDir = Join-Path $root 'GpuVM'
    New-Item -ItemType Directory -Path $guestDir -Force | Out-Null
    # C:\GpuVM would inherit "Authenticated Users: Modify" from C:\ and its contents run as the guest's administrator.
    & icacls.exe $guestDir /setowner '*S-1-5-32-544' /Q | Out-Null
    & icacls.exe $guestDir /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Couldn't restrict the permissions of the guest's C:\GpuVM." }
    Copy-Item -Path (Join-Path (Get-RepoPath 'guest') '*') -Destination $guestDir -Recurse -Force
    Write-JsonFile -Path (Join-Path $guestDir 'guest-config.json') -Data $config['guest']
    foreach ($file in @($Context.GuestFiles)) {
        if (-not $file) { continue }
        if ($file.Sha256 -and (Get-FileSha256 $file.Source) -ne $file.Sha256) {
            throw "The file $($file.Source) changed since it was verified; it won't be copied to the VM."
        }
        $target = Join-Path $guestDir $file.Destination
        New-Item -ItemType Directory -Path $target -Force | Out-Null
        Copy-Item -LiteralPath $file.Source -Destination $target -Force
    }
    if ($Context.GuestJson) {
        foreach ($relative in $Context.GuestJson.Keys) {
            Write-JsonFile -Path (Join-Path $guestDir $relative) -Data $Context.GuestJson[$relative]
        }
    }

    Write-Step 'Copying the GPU driver to the guest'
    $result = Copy-GpuDriverToWindows -FileSet $fileSet -WindowsRoot $root
    Write-Step "Driver copied: $($result.Folders) DriverStore folders and $($result.Files) files"
}
