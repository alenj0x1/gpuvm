# A new Administrators/SYSTEM-only folder (with these subfolders) for what is verified or run as administrator, or,
# with $remove, that folder deleted without following links. $folderCode is guest\run\folders.ps1.
param($folderCode, $prefix, $subfolders, $remove)
. ([scriptblock]::Create($folderCode))
if ($remove) { Remove-GpuVMFolder -Path $remove; return }
$dir = New-GpuVMAdminFolder -Prefix $prefix
foreach ($s in @($subfolders)) { if ($s) { New-Item -ItemType Directory (Join-Path $dir $s) | Out-Null } }
$dir
