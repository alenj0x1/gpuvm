# GpuVM's agent installer in a running machine. setup: an admin-only staging folder and whether the installed agent is
# the same one ($arg = its hash); same: the installed program copied there; install: guest\agent\install.ps1 (its
# text in $arg) setting up the agent's user and sign-in, leaving its service running; clean: the folder deleted.
param($step, $arg, $dir, $extra)
switch ($step) {
    'setup' {
        $installed = 'C:\Program Files\GpuVM Agent\gpuvm-agent.exe'
        $same = (Test-Path -LiteralPath $installed) -and (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash -eq $arg
        $dir = Join-Path $env:SystemRoot "Temp\GpuVMAgentSetup-$([guid]::NewGuid().ToString('n'))"
        New-Item -ItemType Directory -Path $dir | Out-Null
        & icacls.exe $dir /setowner '*S-1-5-32-544' /Q | Out-Null
        & icacls.exe $dir /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Couldn't restrict $dir." }
        [ordered]@{ Dir = $dir; Same = $same; Installed = $installed }
    }
    'same' {
        Copy-Item -LiteralPath $arg -Destination $dir
        if ($extra) { [IO.File]::WriteAllText((Join-Path $dir 'VERSION'), $extra) }
    }
    'install' { & ([scriptblock]::Create($arg)) -Staging $dir -SignInAs $extra -KeepService }
    'clean' { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue }
}
