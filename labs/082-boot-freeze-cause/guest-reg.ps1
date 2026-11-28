# Lab 082: reads or changes the SYSTEM or SOFTWARE hive of a machine that is off (its disk mounted here).
# guest-reg.ps1 -Disk <disk.vhdx> -Hive SYSTEM|SOFTWARE -Command query|set -Key <path under the hive> [-Name n -Value v -Type REG_DWORD]
# In SYSTEM, "CurrentControlSet" is replaced by the control set the guest boots with.
param(
    [Parameter(Mandatory)][string]$Disk,
    [ValidateSet('SYSTEM', 'SOFTWARE')][string]$Hive = 'SYSTEM',
    [ValidateSet('query', 'set', 'delete')][string]$Command = 'query',
    [Parameter(Mandatory)][string]$Key,
    [string]$ValueName,
    [string]$Value,
    [string]$Type = 'REG_DWORD'
)
$ErrorActionPreference = 'Stop'
$img = Mount-DiskImage -ImagePath $Disk -Access $(if ($Command -eq 'query') { 'ReadOnly' } else { 'ReadWrite' }) -PassThru
$mountName = "HKLM\lab082-$PID"
try {
    $part = $img | Get-Disk | Get-Partition | Where-Object Size -gt 20GB
    $vol = $part.AccessPaths | Where-Object { $_ -like '\\?\Volume*' }
    $file = Join-Path $vol "Windows\System32\config\$Hive"
    & reg.exe load $mountName $file | Out-Null
    if ($LASTEXITCODE) { throw "reg load failed" }
    $path = $Key
    if ($Hive -eq 'SYSTEM') {
        $cur = (& reg.exe query "$mountName\Select" /v Current | Select-String 'Current').ToString().Trim() -split '\s+' | Select-Object -Last 1
        $path = $path -replace 'CurrentControlSet', ('ControlSet{0:D3}' -f [Convert]::ToInt32($cur, 16))
    }
    $full = "$mountName\$path"
    switch ($Command) {
        'query' { & reg.exe query $full /s }
        'set' { & reg.exe add $full /v $ValueName /t $Type /d $Value /f }
        'delete' { & reg.exe delete $full /v $ValueName /f }
    }
} finally {
    [GC]::Collect()
    & reg.exe unload $mountName | Out-Null
    Dismount-DiskImage -ImagePath $Disk | Out-Null
}
