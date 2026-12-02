# Lab 089: builds only the fork's WGC helper (or -Target all) with -Jobs cores at idle priority, so the PC, its
# machines and the viewer keep the CPU while it compiles (a full -j12 build froze the PC on 2026-12-01).
param([string]$Target = 'sunshine_wgc_capture', [int]$Jobs = 2, [string]$Fork = (Join-Path $PSScriptRoot '..\..\..\gpuvm-sunshine'))
$env:MSYSTEM = 'UCRT64'; $env:CHERE_INVOKING = '1'; $env:MSYS2_PATH_TYPE = 'inherit'
$t = if ($Target -eq 'all') { '' } else { $Target }
$p = Start-Process C:\msys64\usr\bin\bash.exe -ArgumentList '-lc', "`"ninja -C build -j$Jobs $t`"" -WorkingDirectory $Fork `
    -NoNewWindow -PassThru -RedirectStandardOutput (Join-Path $Fork 'build-helper.log') -RedirectStandardError (Join-Path $Fork 'build-helper.err')
try { $p.PriorityClass = 'Idle' } catch { }
$p.WaitForExit()
Get-Content (Join-Path $Fork 'build-helper.log') -Tail 4
Get-Content (Join-Path $Fork 'build-helper.err') -Tail 10
"exit $($p.ExitCode)"
