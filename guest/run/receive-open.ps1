# Opens a copy into the desktop of the user signed in: an admin-only folder receives the archive, unpacked at the end.
param($id, $folder, $resolver, $folderCode)
. ([scriptblock]::Create($folderCode))
$desktop = $null
$profilePath = $null
$sid = $null
$user = (Get-CimInstance Win32_ComputerSystem).UserName
if ($user) {
    try {
        $sid = ([Security.Principal.NTAccount]$user).Translate([Security.Principal.SecurityIdentifier]).Value
        $profilePath = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid").ProfileImagePath
        $desktop = & ([scriptblock]::Create($resolver)) "Registry::HKEY_USERS\$sid\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" $profilePath
    }
    catch { $desktop = $null }
}
if (-not $desktop) {
    $desktop = [Environment]::GetFolderPath('Desktop')
    $profilePath = $env:USERPROFILE
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
}
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
if (-not (Test-Path $tar)) { return @{ error = 'Windows in the machine has no tar.exe (Windows 10 1803 or later is needed).' } }
try { $guard = Enter-GpuVMDestination -ProfilePath $profilePath -Desktop $desktop -Folder $folder -Id $id -Create }
catch { return @{ error = "$($_.Exception.Message)" } }
try {
    $dest = $guard.Dest
    if ($folder -eq 'Received') {
        $shown = @{ es = 'Recibidos' }[[Globalization.CultureInfo]::InstalledUICulture.TwoLetterISOLanguageName]
        $ini = Join-Path $dest 'desktop.ini'
        if ($shown -and -not (Test-Path -LiteralPath $ini)) {
            # CreateNew: never written through a file (or link) put there in the meantime.
            $bytes = [Text.Encoding]::Unicode.GetPreamble() + [Text.Encoding]::Unicode.GetBytes("[.ShellClassInfo]`r`nLocalizedResourceName=$shown`r`n")
            $s = [IO.FileStream]::new($ini, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
            try { $s.Write([byte[]]$bytes, 0, $bytes.Length) } finally { $s.Dispose() }
            (Get-Item -LiteralPath $ini -Force).Attributes = 'Hidden, System'
            # Explorer only reads desktop.ini in a folder marked read-only (files can still go in).
            $dir = Get-Item -LiteralPath $dest -Force
            $dir.Attributes = $dir.Attributes -bor [IO.FileAttributes]::ReadOnly
        }
    }
}
finally { & $guard.Close }
# On the destination's volume, so what is unpacked there moves into place without being copied. The archive
# arrives in a folder of its own and is unpacked when the copy closes.
$volume = [IO.Path]::GetPathRoot($dest)
$staging = New-GpuVMAdminFolder -Volume $volume -Prefix 'GpuVM-receive'
$archive = New-GpuVMAdminFolder -Volume $volume -Prefix 'GpuVM-receive-tar'
$drive = [IO.DriveInfo]::new($volume)
@{ dest = $dest; staging = $staging; archive = (Join-Path $archive 'in.tar'); free = [int64]$drive.AvailableFreeSpace
    profile = $profilePath; desktop = $desktop; sid = $sid }
