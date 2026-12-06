# Games mode driven from the machine page with real clicks on a disposable with the PC's GPU shared: its options and warnings, the
# restart that applies it (the disposable isn't swept meanwhile), what it leaves in the machine's Windows (DLSS's
# nvapi, the OpenGL and Vulkan bridge, the processors kept awake, OpenGL on the GPU), NVIDIA updates changed live, and
# turning it off again, which gives NVIDIA's own files back.
. (Join-Path $PSScriptRoot '15-machine-ui.ps1')

$script:GmOn = '^(On|Activado)$'
$script:GmOff = '^(Off|Desactivado)$'
$script:GmRows = [ordered]@{
    games = '^(Windows as it comes|Windows tal como viene|Windows in the machine set up for games|Windows en la máquina preparado para juegos)'; direct = '^(Straight to the GPU|Directo a la GPU)$'; awake = '^(Processors always awake|Procesadores siempre activos)$'
    gl = '^(OpenGL and Vulkan|OpenGL y Vulkan)$'; dlss = '^DLSS$'; updates = '^(NVIDIA updates|Actualizaciones de NVIDIA)$'
}
$script:GmApply = '^(Shut down and apply|Apagar y aplicar)$'

# The On or Off button of an option: the first one after the option's title, in reading order.
function Find-GmChoice([string]$Row, [string]$Choice) {
    $seen = $false
    foreach ($e in (Get-AllUnder (Get-MainElement))) {
        $n = try { $e.Current.Name } catch { '' }
        if (-not $seen) { if ($n -match $script:GmRows[$Row]) { $seen = $true }; continue }
        if ($n -match $Choice) { return $e }
    }
    $null
}

function Set-GmChoice([string]$Row, [string]$Choice) {
    $b = Wait-For { Find-GmChoice $Row $Choice } 8
    if (-not $b) { return $false }
    $null = Show-MuMain
    Show-MuElement $b
    if (-not (Press $b)) { $null = Invoke-Element $b }
    Start-Sleep -Milliseconds 400
    $true
}

function Test-GmShown([string]$Row) { [bool](Find-Named (Get-MainElement) $script:GmRows[$Row]) }

function Find-GmButton([string]$Pattern) { Find-MuTyped (Get-MainElement) ([Windows.Automation.ControlType]::Button) $Pattern | Select-Object -First 1 }

# A command in the machine's Windows through the agent, retried while Windows is still starting after a restart.
function Invoke-GmGuest($S, [string]$Vm, [string]$Command, [double]$Seconds = 300) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        $r = Invoke-MuTool $S 'run' @{ machine = $Vm; command = $Command; intent = 'Checking games mode' } 120
        $t = Get-MuText $r
        if ((Test-MuOk $r) -and $t -match 'GM-END') { return $t }
        Start-Sleep -Seconds 5
    } while ((Get-Date) -lt $deadline)
    $t
}

# What games mode leaves in Windows, one KEY=value per line (ASCII only: it runs in the guest).
$script:GmProbe = @'
$s32 = "$env:SystemRoot\System32"
$nv = Get-ChildItem "$s32\HostDriverStore\FileRepository" -Directory -ErrorAction SilentlyContinue | Where-Object { Test-Path (Join-Path $_.FullName 'nvoglv64.dll') } | Select-Object -First 1
"NVSTORE=" + [bool]$nv
"NVAPI_ORIG=" + (Test-Path "$s32\nvapi64_orig.dll")
"GL64_KEPT=" + ($nv -and (Test-Path (Join-Path $nv.FullName 'nvoglv64_nv.dll')))
"GL32_KEPT=" + ($nv -and (Test-Path (Join-Path $nv.FullName 'nvoglv32_nv.dll')))
"NGX=" + (Get-ItemProperty 'HKLM:\SOFTWARE\NVIDIA Corporation\Global\NGXCore' -Name FullPath -ErrorAction SilentlyContinue).FullPath
"PAIRING=" + (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\GraphicsDrivers' -Name GpuVirtualizationFlags -ErrorAction SilentlyContinue).GpuVirtualizationFlags
if (-not ('GmGl' -as [type])) {
Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Windows.Forms;
public static class GmGl {
  [StructLayout(LayoutKind.Sequential)] struct PFD { public ushort size, ver; public uint flags; public byte type, color, r, rs, g, gs, b, bs, a, ash, acc, accr, accg, accb, acca, depth, stencil, aux, layer, res; public uint lmask, vmask, dmask; }
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("gdi32.dll")] static extern int ChoosePixelFormat(IntPtr dc, ref PFD p);
  [DllImport("gdi32.dll")] static extern bool SetPixelFormat(IntPtr dc, int f, ref PFD p);
  [DllImport("opengl32.dll")] static extern IntPtr wglCreateContext(IntPtr dc);
  [DllImport("opengl32.dll")] static extern bool wglMakeCurrent(IntPtr dc, IntPtr rc);
  [DllImport("opengl32.dll")] static extern bool wglDeleteContext(IntPtr rc);
  [DllImport("opengl32.dll")] static extern IntPtr glGetString(uint n);
  public static string Renderer() {
    using (var f = new Form()) {
      f.ShowInTaskbar = false; f.Opacity = 0; f.Show();
      IntPtr dc = GetDC(f.Handle);
      var p = new PFD(); p.size = (ushort)Marshal.SizeOf(p); p.ver = 1; p.flags = 4 | 32 | 1; p.color = 32; p.depth = 24;
      int i = ChoosePixelFormat(dc, ref p); SetPixelFormat(dc, i, ref p);
      IntPtr rc = wglCreateContext(dc);
      if (rc == IntPtr.Zero || !wglMakeCurrent(dc, rc)) return "no context";
      string s = Marshal.PtrToStringAnsi(glGetString(0x1F01));
      wglMakeCurrent(IntPtr.Zero, IntPtr.Zero); wglDeleteContext(rc);
      return s;
    }
  }
}
"@
}
"GL=" + [GmGl]::Renderer()
"GM-END"
'@

# What only an administrator sees (the agent's protected folder, the firewall), read as SYSTEM through GpuVM's host.
$script:GmSystemProbe = @'
$ProgressPreference = 'SilentlyContinue'
"GAMES=" + ((Get-Content 'C:\ProgramData\GpuVM\Agent\games.json' -Raw -ErrorAction SilentlyContinue) -replace '\s', '')
$schemes = 'HKLM:\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes'
$active = (Get-ItemProperty $schemes).ActivePowerScheme
$idle = Get-ItemProperty "$schemes\$active\54533251-82be-4824-96c1-47b60b740d00\5d76a2ca-e8c0-402f-a133-2158492d58ad" -ErrorAction SilentlyContinue
"AWAKE=" + ($idle.ACSettingIndex -eq 1 -and $idle.DCSettingIndex -eq 1)
"RULE=" + [bool]((& netsh advfirewall firewall show rule name=GpuVM-NVIDIA-updates verbose 2>&1) -match 'nvngx_update')
'@

function Invoke-GmSystem([string]$Vm, [string]$Command) {
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($Command))
    $ask = @{ file = 'WindowsPowerShell/v1.0/powershell.exe'; args = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc); timeoutMs = 60000 } | ConvertTo-Json -Compress
    $out = & (Join-Path (Split-Path $script:GmExe) 'gpuvm-host.exe') hcs ask $Vm sys.exec $ask --timeout 75 2>&1 | Out-String
    try { $j = $out | ConvertFrom-Json; if ($j.ok) { return [string]$j.result.result.stdout } } catch { }
    $out
}

# The machine's state for games mode: what the person's session sees and what only SYSTEM sees.
function Get-GmState($S, [string]$Vm, [double]$Seconds = 300) {
    $o = Read-GmProbe (Invoke-GmGuest $S $Vm $script:GmProbe $Seconds)
    $sys = Read-GmProbe (Invoke-GmSystem $Vm $script:GmSystemProbe)
    foreach ($k in 'GAMES', 'AWAKE', 'RULE') { $o[$k] = $sys[$k] }
    $o
}

function Read-GmProbe([string]$Text) {
    $o = @{}
    foreach ($l in ($Text -split "`r?`n")) { if ($l -match '^([A-Z0-9_]+)=(.*)$') { $o[$Matches[1]] = $Matches[2].Trim() } }
    $o
}

function Wait-GmApplied([string]$Vm, [double]$Seconds = 420) {
    $null = Wait-For { Get-MuBusy } 20
    $idle = Wait-For { -not (Get-MuBusy) } $Seconds
    [pscustomobject]@{ Idle = [bool]$idle; Exists = [bool](Get-GpuVM -Name $Vm -ErrorAction SilentlyContinue); Pill = (Wait-MuPill $script:MuOn 120) }
}

function Test-Suite($Ctx) {
    $script:GmExe = $Ctx.Exe
    $S = $Ctx.Mcp
    if ($S.PSObject.Properties.Name -contains 'Pending' -and $S.Pending) { $null = $S.Pending.Wait(30000); $S.Pending = $null }
    # Two machines don't fit in every PC's memory: the shared one goes, and the next suite that needs it makes a new one.
    if ($Ctx.Machine) { $null = Invoke-Tool $S 'destroy' @{ machine = $Ctx.Machine; force = $true }; $Ctx.Machine = $null }
    $vm = "e2e-games-$('{0:x4}' -f (Get-Random -Maximum 0xFFFF))"
    $r = Invoke-MuTool $S 'create_disposable' @{ template = $Ctx.Template; name = $vm; gpu = $true; memoryGB = 4; task = 'End-to-end games mode' } 600
    $made = (Test-MuOk $r) -and (Get-MuText $r) -match [regex]::Escape($vm)
    Check 'agent create_disposable with the GPU shared' $made (Get-MuText $r)
    if (-not $made) { return }
    try { Test-GmMachine $S $vm }
    finally { try { $null = Invoke-MuTool $S 'destroy' @{ machine = $vm; force = $true } 180 } catch { } }
}

function Test-GmMachine($S, [string]$vm) {
    if (Test-MuPicture) { Exit-MuPicture 'games-start' }
    $null = Show-MuMain
    if (-not (Open-MuPage $vm)) { Check "games mode: $vm's page opens" $false ''; return }
    $null = Press (Find-MuTyped (Get-MainElement) ([Windows.Automation.ControlType]::TabItem) '^(Machine|Máquina)$' | Select-Object -First 1)
    $shown = Wait-For { Test-GmShown 'games' } 8
    Check 'games mode: the machine page shows Games for a machine with a shared GPU' ([bool]$shown) ''
    if (-not $shown) { Shot 'games-no-row'; return }
    $applied = $false
    try {
        Check 'games mode: its options stay hidden while it is off' (-not (Test-GmShown 'direct') -and -not (Test-GmShown 'dlss')) ''
        $null = Set-GmChoice 'games' $script:GmOn
        $all = Wait-For { @($script:GmRows.Keys | Where-Object { -not (Test-GmShown $_) }).Count -eq 0 } 5
        Check 'games mode On: its five options show, all on' ([bool]$all -and [bool](Find-GmButton $script:GmApply)) "missing: $(@($script:GmRows.Keys | Where-Object { -not (Test-GmShown $_) }) -join ', ')"
        $texts = Get-Texts (Get-MainElement)
        Check 'games mode On: the processors, OpenGL, DLSS and updates options each show their warning' (
            $texts -match "Uses more of your PC's processor|Usa más procesador" -and $texts -match 'anti-cheat|antitrampas' -and
            $texts -match "NVIDIA's code is downloaded|El código de NVIDIA se descarga") ''
        Shot 'games-1-options'

        $null = Set-GmChoice 'dlss' $script:GmOff
        $hidden = Wait-For { -not (Test-GmShown 'updates') } 4
        Check 'DLSS Off hides NVIDIA updates' ([bool]$hidden) ''
        $null = Set-GmChoice 'dlss' $script:GmOn
        Check 'DLSS On shows NVIDIA updates again' ([bool](Wait-For { Test-GmShown 'updates' } 4)) ''

        $null = Press (Find-GmButton '^(Discard|Descartar)$')
        Check 'Discard leaves games mode off, its options hidden' ([bool](Wait-For { -not (Test-GmShown 'direct') -and -not (Find-GmButton $script:GmApply) } 4)) ''

        $first = Get-GmState $S $vm
        $null = Set-GmChoice 'games' $script:GmOn
        $go = Wait-For { Find-GmButton $script:GmApply } 4
        $null = Show-MuMain
        if ($first.NVSTORE -ne 'True') {
            # A template without the GPU driver: games mode refuses, says why and changes nothing.
            $script:ExpectedErrors += "Set-GpuVMGames: NVIDIA's nvapi64.dll isn't in the machine's Windows|ui main: NVIDIA's nvapi64.dll isn't in the machine's Windows"
            $null = Press $go
            $w = Wait-GmApplied $vm
            $said = Wait-For { Find-Named (Get-MainElement) 'Update the GPU driver|Actualiza el driver' } 10
            Shot 'games-2-no-driver'
            $p = Get-GmState $S $vm
            Check 'without the GPU driver in Windows: games mode says to update the driver and the machine is back on' ([bool]$said -and $w.Exists -and $w.Pill -match $script:MuOn) "exists $($w.Exists), state $($w.Pill)"
            Check 'without the GPU driver in Windows: nothing of games mode is left (pairing, agent file)' ($p.PAIRING -eq $first.PAIRING -and $p.GAMES -eq $first.GAMES) "pairing '$($first.PAIRING)' -> '$($p.PAIRING)', games.json '$($p.GAMES)'"
            Write-Host '     the template has no GPU driver in its Windows: the rest of games mode is not checked'
            return
        }
        $null = Press $go
        $applied = $true
        $w = Wait-GmApplied $vm
        Check 'Shut down and apply: the disposable restarts with games mode and is still there' ($w.Idle -and $w.Exists -and $w.Pill -match $script:MuOn) "idle $($w.Idle), exists $($w.Exists), state $($w.Pill)"
        Shot 'games-2-applied'
        if (-not $w.Exists) { return }

        $p = Get-GmState $S $vm
        Check 'in Windows: NVIDIA''s nvapi is kept as nvapi64_orig.dll (DLSS)' ($p.NVAPI_ORIG -eq 'True') "nvidia store $($p.NVSTORE)"
        Check 'in Windows: NGXCore points to the machine''s NVIDIA driver folder' ($p.NGX -match 'HostDriverStore') "FullPath '$($p.NGX)'"
        Check 'in Windows: NVIDIA''s OpenGL and Vulkan files are kept next to the bridge (64 and 32 bit)' ($p.GL64_KEPT -eq 'True' -and $p.GL32_KEPT -eq 'True') "64 $($p.GL64_KEPT), 32 $($p.GL32_KEPT)"
        Check 'in Windows: OpenGL draws on the NVIDIA GPU' ($p.GL -match 'NVIDIA') "renderer '$($p.GL)'"
        Check 'in Windows: straight to the GPU (pairing off)' ($p.PAIRING -eq '0') "GpuVirtualizationFlags '$($p.PAIRING)'"
        Check 'in Windows: the processors stay awake' ($p.AWAKE -eq 'True') ''
        Check 'in Windows: the agent has the choices and NVIDIA updates are allowed (no rule)' ($p.GAMES -match '"dlss":true' -and $p.GAMES -match '"nvidiaUpdates":true' -and $p.RULE -eq 'False') "games.json $($p.GAMES), rule $($p.RULE)"

        $null = Set-GmChoice 'updates' $script:GmOff
        $save = Wait-For { Find-GmButton '^(Save|Guardar)$' } 4
        Check 'NVIDIA updates Off saves without a restart' ([bool]$save -and -not (Find-GmButton $script:GmApply)) ''
        $null = Press $save
        $null = Wait-For { -not (Find-GmButton '^(Save|Guardar)$') -and -not (Get-MuBusy) } 60
        $p = Get-GmState $S $vm 120
        Check 'NVIDIA updates Off: the firewall rule blocks NVIDIA''s updater in the running machine' ($p.RULE -eq 'True' -and $p.GAMES -match '"nvidiaUpdates":false') "rule $($p.RULE), games.json $($p.GAMES)"
    }
    finally {
        if ($applied -and (Get-GpuVM -Name $vm -ErrorAction SilentlyContinue)) {
            $null = Show-MuMain
            if (Set-GmChoice 'games' $script:GmOff) {
                $null = Show-MuMain
                $null = Press (Wait-For { Find-GmButton $script:GmApply } 4)
                $w = Wait-GmApplied $vm
                Check 'games mode Off: the disposable restarts without it and is still there' ($w.Idle -and $w.Exists -and $w.Pill -match $script:MuOn) "idle $($w.Idle), exists $($w.Exists), state $($w.Pill)"
                if ($w.Exists) {
                    $p = Get-GmState $S $vm
                    Check 'games mode Off: NVIDIA''s own files are back and nothing of games mode is left' (
                        $p.NVAPI_ORIG -eq 'False' -and $p.GL64_KEPT -eq 'False' -and $p.GL32_KEPT -eq 'False' -and $p.NGX -notmatch 'HostDriverStore' -and
                        $p.PAIRING -eq '' -and $p.AWAKE -eq 'False' -and $p.RULE -eq 'False') (($p.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ', ')
                }
            } else { Check 'games mode Off: its switch can be reached' $false '' }
            Shot 'games-3-off'
        }
    }
}
