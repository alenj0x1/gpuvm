# Disk commands served by GpuVM's own disk engine (gpuvm-host hcs vhd-*) and Windows' Storage module, under the names
# the module uses everywhere.

function Get-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory, ValueFromPipelineByPropertyName)][Alias('FullName')][string]$Path)
    process {
        # A query: its failures are non-terminating, so callers' -ErrorAction applies.
        try {
            $full = (Get-Item -LiteralPath $Path -ErrorAction Stop).FullName
            $info = Invoke-GpuVMHcs @('vhd-info', $full)
        }
        catch {
            $PSCmdlet.WriteError([Management.Automation.ErrorRecord]::new($_.Exception, 'GetVHD', 'ObjectNotFound', $Path))
            return
        }
        $image = Get-DiskImage -ImagePath $full -ErrorAction SilentlyContinue
        $attached = [bool]($image -and $image.Attached)
        [pscustomobject]@{
            Path       = $full
            Size       = [uint64]$info['size']
            FileSize   = [uint64]$info['fileSize']
            ParentPath = $info['parentPath']
            VhdType    = if ($info['parentPath']) { 'Differencing' } else { 'Dynamic' }
            Attached   = $attached
            DiskNumber = if ($attached) { $image.Number } else { $null }
        }
    }
}

function New-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [uint64]$SizeBytes, [string]$ParentPath, [switch]$Dynamic, [switch]$Differencing, [switch]$Fixed)
    if ($ParentPath) { $null = Invoke-GpuVMHcs @('vhd-new', $Path, '--parent', $ParentPath) }
    else { $null = Invoke-GpuVMHcs @('vhd-new', $Path, '--size-gb', [string][math]::Ceiling($SizeBytes / 1GB)) }
    Get-VHD -Path $Path
}

function Resize-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][uint64]$SizeBytes)
    $null = Invoke-GpuVMHcs @('vhd-resize', $Path, [string]$SizeBytes)
}

function Mount-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [switch]$NoDriveLetter, [switch]$ReadOnly, [switch]$Passthru)
    $splat = @{ ImagePath = $Path; NoDriveLetter = $NoDriveLetter; ErrorAction = 'Stop' }
    if ($ReadOnly) { $splat['Access'] = 'ReadOnly' }
    $image = Mount-DiskImage @splat
    if ($Passthru) { Get-VHD -Path $Path } else { $null = $image }
}

function Dismount-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path)
    $null = Dismount-DiskImage -ImagePath $Path -ErrorAction Stop
}

# The result is a dynamic disk that holds the whole chain (a differencing disk comes out standalone).
function Convert-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$DestinationPath, [string]$VHDType)
    $null = Invoke-GpuVMHcs @('vhd-convert', [IO.Path]::GetFullPath($Path), [IO.Path]::GetFullPath($DestinationPath))
}

# Writes a differencing disk into its parent and deletes it.
function Merge-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [string]$DestinationPath)
    $full = [IO.Path]::GetFullPath($Path)
    if ($DestinationPath) {
        $parent = (Get-VHD -Path $full -ErrorAction Stop).ParentPath
        if (-not $parent -or [IO.Path]::GetFullPath($parent) -ne [IO.Path]::GetFullPath($DestinationPath)) { throw "$DestinationPath isn't the parent of $Path." }
    }
    $null = Invoke-GpuVMHcs @('vhd-merge', $full)
}

# Points a differencing disk at another file with the same content (the id check is skipped on purpose).
function Set-VHD {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$ParentPath, [switch]$IgnoreIdMismatch)
    $null = Invoke-GpuVMHcs @('vhd-set-parent', [IO.Path]::GetFullPath($Path), [IO.Path]::GetFullPath($ParentPath))
}

# Gives back the blocks Windows inside no longer uses (the disk must not be in use).
function Optimize-GpuVMDisk {
    param([Parameter(Mandatory)][string]$Path)
    Invoke-GpuVMHcs @('vhd-compact', [IO.Path]::GetFullPath($Path))
}
