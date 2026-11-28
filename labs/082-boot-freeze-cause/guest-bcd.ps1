# Lab 082: reads or changes the boot configuration (BCD) of a machine that is off, on its EFI partition.
# guest-bcd.ps1 -Disk <disk.vhdx> [-Set '<bcdedit args>', ...]   without -Set: prints the store (/enum all)
# Example: -Set '/set {default} recoveryenabled No', '/set {default} bootstatuspolicy IgnoreAllFailures'
param([Parameter(Mandatory)][string]$Disk, [string[]]$Set = @())
$ErrorActionPreference = 'Stop'
$img = Mount-DiskImage -ImagePath $Disk -Access $(if ($Set) { 'ReadWrite' } else { 'ReadOnly' }) -PassThru
$copy = Join-Path $env:TEMP "lab082-bcd-$PID"
try {
    $esp = $img | Get-Disk | Get-Partition | Where-Object GptType -eq '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
    $vol = $esp.AccessPaths | Where-Object { $_ -like '\\?\Volume*' }
    $file = Join-Path $vol 'EFI\Microsoft\Boot\BCD'
    Copy-Item -LiteralPath $file $copy -Force
    foreach ($s in $Set) {
        $a = @('/store', $copy) + ($s -split ' ')
        & bcdedit.exe @a
        if ($LASTEXITCODE) { throw "bcdedit $s failed" }
    }
    if ($Set) {
        Copy-Item $copy -Destination $file -Force
    }
    & bcdedit.exe /store $copy /enum '{default}'
} finally {
    Remove-Item $copy, "$copy.LOG*" -Force -ErrorAction SilentlyContinue
    Dismount-DiskImage -ImagePath $Disk | Out-Null
}
