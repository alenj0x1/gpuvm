# winget (App Installer) provisioned for every user. stamp: what GpuVM last installed ($a = the stamp's path); dir:
# an admin-only folder for the packages; install: each file checked again (hash, Microsoft's signature) before
# Windows provisions them, with the store-free policies and the stamp; clean: the folder deleted.
param($step, $a, $list, $stamp, $policies, $stampPath)
switch ($step) {
    'stamp' { if (Test-Path -LiteralPath $a -PathType Leaf) { [IO.File]::ReadAllText($a) } else { '' } }
    'dir' {
        $dir = Join-Path $env:SystemRoot "Temp\GpuVMWinget-$([guid]::NewGuid().ToString('n'))"
        New-Item -ItemType Directory -Path $dir | Out-Null
        & icacls.exe $dir /setowner '*S-1-5-32-544' /Q | Out-Null
        & icacls.exe $dir /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Couldn't restrict $dir." }
        $dir
    }
    'install' {
        $ErrorActionPreference = 'Stop'
        $dir = $a
        $microsoft = 'CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US'
        $byRole = @{ bundle = @(); license = @(); dependency = @() }
        foreach ($f in $list) {
            $path = Join-Path $dir $f.name
            # Checked again here: what Windows installs is exactly what this PC verified.
            if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $f.sha256) { throw "$($f.name) isn't the file GpuVM sent." }
            if ($f.role -ne 'license') {
                $signature = Get-AuthenticodeSignature -LiteralPath $path
                if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -ne $microsoft) { throw "$($f.name) doesn't carry Microsoft's signature." }
            }
            $byRole[$f.role] += $path
        }
        Add-AppxProvisionedPackage -Online -PackagePath $byRole['bundle'][0] -DependencyPackagePath $byRole['dependency'] -LicensePath $byRole['license'][0] | Out-Null
        $key = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppInstaller'
        if (-not (Test-Path $key)) { New-Item -Path $key -Force | Out-Null }
        foreach ($name in $policies.Keys) { Set-ItemProperty -Path $key -Name $name -Value ([int]$policies[$name]) -Type DWord }
        # The agent's data folder exists (its install made it, SYSTEM and Administrators only); never through a link.
        $parent = Split-Path $stampPath -Parent
        if (-not (Test-Path -LiteralPath $parent)) { throw "$parent doesn't exist: the agent isn't installed." }
        if ((Get-Item -LiteralPath $parent -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$parent is a link." }
        [IO.File]::WriteAllText($stampPath, $stamp)
        $p = Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq 'Microsoft.DesktopAppInstaller' | Select-Object -First 1
        if (-not $p) { throw 'App Installer isn''t provisioned after its install.' }
        [string]$p.Version
    }
    'clean' { Remove-Item -LiteralPath $a -Recurse -Force -ErrorAction SilentlyContinue }
}
