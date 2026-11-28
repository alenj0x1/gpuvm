# GpuVM's Sunshine in the machine. -Step differ: the files whose hash isn't the one given; prepare: Sunshine stopped
# for the new files (only over the version the fork was built from); lock: Users lose access to its config; start.
param($step, $hashes, $pinned, $forkHash)
$dir = 'C:\Program Files\Sunshine'
switch ($step) {
    'differ' {
        foreach ($key in $hashes.Keys) {
            $path = Join-Path $dir $key
            if (-not (Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $hashes[$key]) { $key }
        }
    }
    'prepare' {
        $exe = "$dir\sunshine.exe"
        if (-not (Test-Path -LiteralPath $exe)) { throw 'Sunshine isn''t installed in the VM.' }
        $version = [string](Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
        $isFork = $version -like '0.0.0-*' -or (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -eq $forkHash
        if (-not $isFork -and $version -and $version -notlike "$pinned*") {
            throw "The VM has Sunshine $version and GpuVM's is built on $pinned; update the VM's Sunshine first (Update-GpuVMComponent)."
        }
        Get-Service | Where-Object { $_.Name -like '*sunshine*' } | Stop-Service -Force -ErrorAction SilentlyContinue -WarningAction SilentlyContinue
        Get-Process sunshine, sunshine_wgc_capture -ErrorAction SilentlyContinue | Stop-Process -Force
        New-Item -ItemType Directory -Force "$dir\tools" | Out-Null
    }
    'lock' {
        $config = "$dir\config"
        & icacls.exe $config /inheritance:d /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Couldn't change the permissions of $config." }
        # Users and sandboxed Store apps lose read access: the signed-in user must never read Sunshine's keys.
        & icacls.exe $config /remove:g '*S-1-5-32-545' '*S-1-15-2-1' '*S-1-15-2-2' /T /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Couldn't take Users' access off $config." }
    }
    'start' {
        Get-Service | Where-Object { $_.Name -like '*sunshine*' } | Start-Service -ErrorAction SilentlyContinue
    }
}
