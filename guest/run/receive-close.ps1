# Unpacks the archive, measures it, gives it to the user and moves it to the desktop (or deletes it all when cancelled).
param($id, $cancel, $folderCode, $r)
. ([scriptblock]::Create($folderCode))
$ok = $false
$err = ''
if (-not $cancel) {
    if (Test-Path -LiteralPath $r.archive) {
        $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
        $psi = [Diagnostics.ProcessStartInfo]::new($tar, "-x -f `"$($r.archive)`" -C `"$($r.staging)`"")
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardError = $true
        $p = [Diagnostics.Process]::Start($psi)
        $stderr = $p.StandardError.ReadToEndAsync()
        $null = $p.WaitForExit(600000)
        $ok = $p.HasExited -and $p.ExitCode -eq 0
        if (-not $ok) { try { $p.Kill() } catch { }; $err = "tar $(if ($p.HasExited) { $p.ExitCode } else { 'still running' }): $("$($stderr.Result)".Trim())" }
    }
    else { $ok = $true }
    if ($ok) {
        try { Restore-GpuVMNames -Staging $r.staging -Map (Join-Path (Split-Path $r.archive -Parent) 'names.json') }
        catch { $ok = $false; $err = "$($_.Exception.Message)" }
    }
}
Remove-GpuVMFolder -Path (Split-Path $r.archive -Parent)
$names = @()
$bytes = [int64]0; $files = 0
if ($ok) {
    try {
        $items = @(Get-ChildItem -LiteralPath $r.staging -Force)
        # Measured where only administrators can write: the sender compares it with what it sent.
        foreach ($item in $items) {
            if ($item.PSIsContainer) {
                foreach ($f in Get-ChildItem -LiteralPath $item.FullName -Recurse -File -Force) { $bytes += $f.Length; $files++ }
            }
            else { $bytes += $item.Length; $files++ }
        }
        $who = New-Object Security.Principal.SecurityIdentifier $r.sid
        foreach ($item in $items) {
            $acl = $item.GetAccessControl('Access')
            $rule = if ($item.PSIsContainer) {
                New-Object Security.AccessControl.FileSystemAccessRule ($who, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow')
            }
            else { New-Object Security.AccessControl.FileSystemAccessRule ($who, 'FullControl', 'Allow') }
            $acl.AddAccessRule($rule)
            $item.SetAccessControl($acl)
        }
        $guard = Enter-GpuVMDestination -ProfilePath $r.profile -Desktop $r.desktop -Folder $r.folder -Id $id
        try {
            if ($guard.Dest -ne $r.dest) { throw "The destination changed to $($guard.Dest)." }
            foreach ($item in $items) {
                $name = $item.Name
                $base = if ($item.PSIsContainer) { $name } else { [IO.Path]::GetFileNameWithoutExtension($name) }
                $ext = if ($item.PSIsContainer) { '' } else { [IO.Path]::GetExtension($name) }
                # [IO.Directory]::Move and [IO.File]::Move fail when the target exists; Move-Item would move into a folder (or junction).
                for ($i = 2; ; $i++) {
                    $target = Join-Path $r.dest $name
                    if (-not (Test-Path -LiteralPath $target)) {
                        try {
                            if ($item.PSIsContainer) { [IO.Directory]::Move($item.FullName, $target) } else { [IO.File]::Move($item.FullName, $target) }
                            break
                        }
                        catch { if (-not (Test-Path -LiteralPath $target) -or $i -gt 1000) { throw } }
                    }
                    $name = "$base ($i)$ext"
                }
                $names += $name
            }
        }
        finally { & $guard.Close }
    }
    catch {
        $ok = $false
        $err = "$($_.Exception.Message)"
    }
}
# Not Remove-Item -Recurse (Windows PowerShell 5.1 goes into junctions): see Remove-GpuVMFolder.
Remove-GpuVMFolder -Path $r.staging
@{ ok = $ok; names = $names; error = $err; dest = $r.dest; bytes = $bytes; files = $files }
