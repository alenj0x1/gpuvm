# Convert-VHD keeps every block ever written: on the copy, the compaction reads NTFS's free space and gives those
# blocks back.
function Compress-GpuVMDiskCopy {
    param([Parameter(Mandatory)][string]$Path)
    $before = (Get-Item -LiteralPath $Path).Length
    Write-Step 'Giving back the space Windows no longer uses'
    $null = Optimize-GpuVMDisk -Path $Path
    $after = (Get-Item -LiteralPath $Path).Length
    [math]::Max([int64]0, [int64]($before - $after))
}
