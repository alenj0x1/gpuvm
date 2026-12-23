# The app around the picture: its pages and settings, the title bar, the Library, the tray, the time an agent's
# request waits for an answer, the service started and stopped from Settings, and what is left on screen.

$script:CheckIds['R71'] = 'overlays: the agent''s notch shows on the picture where the person placed the notices'
$script:CheckIds['R72'] = 'no flash: each page of the app opens within 3 s without a white or black flash or a captioned window'
$script:CheckIds['R73'] = 'no flash: switching the theme and back'
$script:CheckIds['R74'] = 'no flash: a request''s dock appearing over the picture'
$script:CheckIds['R76'] = 'no flash: going Home from the picture'
$script:CheckIds['R78'] = 'no flash: the agent destroying its machine, and nothing of it is left on screen'
$script:CheckIds['R79'] = 'GpuVM shows no captioned windows and still responds at the end of the run'
$script:CheckIds['R88'] = 'tray: with "Stay in the tray", the close button hides the window, GpuVM keeps running, and its icon is in the notification area'
$script:CheckIds['R89'] = 'tray: a left click on the icon brings the window back, and a right click shows Open GpuVM and Quit'
$script:CheckIds['R90'] = 'tray: Quit with a machine on keeps GpuVM watching; "Stop watching and quit" ends it, and GpuVM opens again'
$script:CheckIds['R91'] = 'Settings > Service: Stop and Start, as Windows reports them'
$script:CheckIds['R92'] = 'a request''s Windows notification stays on screen for 10 s'
$script:CheckIds['R93'] = 'GpuVM''s hidden event and tray windows exist'
$script:CheckIds['R94'] = 'title bar: Minimize, back, Maximize to the work area, and Restore'
$script:CheckIds['R95'] = 'Library: Create disk says the shared disk was created and lists it'
$script:CheckIds['R96'] = 'Time to answer at its minimum: an unanswered request ends as not answered within 120 s, and its dock goes'
$script:CheckIds['R97'] = 'a second agent''s take_machine on a machine shows the person a dock'

# ---------- the person's settings: read, changed, and put back

$script:Tabs = @{
    Window = '^(Window|Ventana)$'; Captures = '^(Captures|Capturas)$'; Agents = '^(Agents|Agentes)$'
    Look = '^(Appearance|Apariencia)$'; Service = '^(Service|Servicio)$'
}
$script:Prefs = [ordered]@{
    'last 30 s'        = @('Captures', @('^(Off|Desactivado)$', '^(On|Activado)$'))
    'going Home'       = @('Window', @('^(Keep it connected|Mantenerla conectada)$', '^(Disconnect it|Desconectarla)$'))
    'closing'          = @('Window', @('^(Quit completely|Salir por completo)$', '^(Stay in the tray|Quedarse en la bandeja)$'))
    'machines on quit' = @('Window', @('^(Leave them on|Dejarlas encendidas)$', '^(Shut them down|Apagarlas)$'))
    'prompts after quitting' = @('Window', @('^(Show them|Mostrarlos)$', '^(Don''t show them|No mostrarlos)$'))
    'theme'            = @('Look', @('^(System|Sistema)$', '^(Light|Claro)$', '^(Dark|Oscuro)$'))
    'notices'          = @('Look', @('^(Notices over the picture|Avisos sobre la imagen)$', '^(Only in the side panel|Solo en el panel lateral)$'))
    'service'          = @('Service', @('^(With GpuVM|Con GpuVM)$', '^(With Windows|Con Windows)$', '^Manual$'))
}

# The person's value of a setting, or $null when it can't be read.
function Read-Pref([string]$Name) {
    $p = $script:Prefs[$Name]
    $null = Show-Main
    if (-not (Open-Settings $script:Tabs[$p[0]])) { Write-Real "     Settings > $($p[0]) didn't open"; return $null }
    Wait-For { Read-Radio $p[1] } 4
}

# Sets a setting to the option matching $Want; the person's value is kept to be put back. $null when done, else why not.
function Set-Pref($S, [string]$Name, [string]$Want) {
    $p = $script:Prefs[$Name]
    $was = Read-Pref $Name
    if (-not $was) { return "Settings > $($p[0]): $Name isn't readable" }
    if (-not $S.Settings.Contains($Name)) { $S.Settings[$Name] = $was }
    $option = @($p[1] | Where-Object { $_ -match [regex]::Escape($Want) -or $_ -eq $Want }) | Select-Object -First 1
    if (-not (Select-Radio $option)) { return "Settings > $($p[0]): $Name couldn't be set to $Want" }
    $null
}

# Puts a setting back as the person had it; $true when it is (or was never changed).
function Restore-Pref($S, [string]$Name) {
    if (-not $S.Settings.Contains($Name)) { return $true }
    $was = $S.Settings[$Name]
    $p = $script:Prefs[$Name]
    $ok = (Open-Settings $script:Tabs[$p[0]]) -and (Select-Radio $was) -and ((Read-Radio $p[1]) -eq $was)
    if ($ok) { $S.Settings.Remove($Name); $S.Restore.Add("$Name back to $(Get-Label $was)") }
    else { Write-Real "     $Name couldn't be put back to $(Get-Label $was)" }
    $ok
}

function Restore-Prefs($S) {
    foreach ($name in @($S.Settings.Keys)) { $null = Restore-Pref $S $name }
}

# ---------- pages, theme, title bar, Library

function Test-Pages($S) {
    $null = Show-Main
    Exit-Picture
    $pages = [ordered]@{ Home = '^(Home|Inicio)$'; Library = '^(Library|Biblioteca|Profiles, disks and ISOs|Perfiles, discos e ISOs)$'; Agents = '^(Agents|Agentes)'; Settings = '^(Settings|Ajustes)$' }
    $bad = [Collections.Generic.List[string]]::new(); $times = [Collections.Generic.List[string]]::new()
    # Filmed for 2.5 s after the click: the page must be open by then.
    foreach ($k in @($pages.Keys) + 'Home') {
        $side = Wait-For { Get-Side $pages[$k] } 5
        if (-not $side) { $bad.Add("$k not in the sidebar"); continue }
        $m = Measure-Flash "page $k" { Use-Element $side } 2500
        $open = Wait-For { $x = Get-Side $pages[$k]; $x -and $x.Current.ClassName -match '\bactive\b' } 0.5 100
        $times.Add("$k $(if ($open) { 'open' } else { 'not open after 3 s' })")
        if (-not $m.Ok -or -not $open) { $bad.Add($m.Detail) }
    }
    Pass R72 (-not $bad.Count) "$($times -join ', ')$(if ($bad.Count) { "; $($bad -join '; ')" })"

    try {
        $was = Read-Pref 'theme'
        $other = @($script:Prefs['theme'][1] | Where-Object { $_ -ne $was -and $_ -notmatch 'System' }) | Select-Object -First 1
        $S.Settings['theme'] = $was
        $m1 = Measure-Flash 'switching the theme' { Use-Element (Get-Radio $other) } 2500
        $m2 = Measure-Flash 'switching the theme back' { Use-Element (Get-Radio $was) } 2500
        $back = Wait-For { Test-On (Get-Radio $was) } 3
        Pass R73 ($was -and $m1.Ok -and $m2.Ok -and $m1.Result -and $back) "theme $(Get-Label $was) -> $(Get-Label $other) -> back: $([bool]$back); $($m1.Detail); $($m2.Detail)"
    }
    finally { $null = Restore-Pref $S 'theme' }

    Test-TitleBar $S
    Test-SharedDisk $S
}

function Test-TitleBar($S) {
    $app = Get-App
    $h = $app.Main
    $button = { param($p) $top = [RealWin]::Rect($h)[1]; Find-All (Get-MainElement) 'Button' $p | Where-Object { $_.Current.BoundingRectangle.Y -lt $top + 60 } | Select-Object -First 1 }
    $wasZoomed = [RealMore]::IsZoomed($h)
    $rect = [RealWin]::Rect($h)
    $steps = [Collections.Generic.List[string]]::new(); $ok = $true
    try {
        $null = Show-Main
        $min = (Use-Element (& $button '^(Minimize|Minimizar)$')) -and (Wait-For { [RealWin]::IsIconic($h) } 4)
        $steps.Add("minimized: $([bool]$min)")
        $null = [RealMore]::ShowWindow($h, 9); $null = [RealWin]::Front($h)
        $back = Wait-For { -not [RealWin]::IsIconic($h) -and [RealWin]::IsWindowVisible($h) } 4
        $steps.Add("back: $([bool]$back)")
        $ok = $min -and $back
        Start-Sleep -Milliseconds 500
        $covers = { $r = [RealWin]::Rect($h); $wa = [Windows.Forms.Screen]::FromHandle($h).WorkingArea; $r[0] -le $wa.X + 2 -and $r[1] -le $wa.Y + 2 -and $r[0] + $r[2] -ge $wa.Right - 2 -and $r[1] + $r[3] -ge $wa.Bottom - 2 }
        foreach ($step in $(if ($wasZoomed) { 'restore', 'maximize' } else { 'maximize', 'restore' })) {
            if ($step -eq 'maximize') {
                $done = (Use-Element (& $button '^(Maximize|Maximizar)$')) -and (Wait-For { [RealMore]::IsZoomed($h) -and (& $covers) } 4)
                $steps.Add("maximized to the work area: $([bool]$done)")
            }
            else {
                $done = (Use-Element (& $button '^(Restore|Restaurar)$')) -and (Wait-For { -not [RealMore]::IsZoomed($h) } 4)
                $steps.Add("restored: $([bool]$done)")
            }
            $ok = $ok -and $done
            Start-Sleep -Milliseconds 500
        }
    }
    finally {
        if ([RealWin]::IsIconic($h)) { $null = [RealMore]::ShowWindow($h, 9) }
        if ($wasZoomed -and -not [RealMore]::IsZoomed($h)) { $null = [RealMore]::ShowWindow($h, 3) }
        if (-not $wasZoomed -and [RealMore]::IsZoomed($h)) { $null = [RealMore]::ShowWindow($h, 9) }
        if (-not $wasZoomed) { $null = [RealMore]::MoveWindow($h, $rect[0], $rect[1], $rect[2], $rect[3], $true) }
    }
    Pass R94 ([bool]$ok) ($steps -join '; ')
}

function Set-Text($Element, [string]$Text) {
    $p = $null
    if (-not $Element -or -not $Element.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { return $false }
    try { $p.SetValue($Text) } catch { return $false }
    Start-Sleep -Milliseconds 200
    $p.Current.Value -eq $Text
}

# The shared disk is created in the app; deleting it asks for administrator permission there, so the console does it.
function Test-SharedDisk($S) {
    $name = "real-$($S.Tag)"
    $esc = [regex]::Escape($name)
    $dialog = { Find-One (Get-MainElement) '' '^(New shared disk|Nuevo disco compartido)$' }
    try {
        $opened = Open-Side '^(Library|Biblioteca|Profiles, disks and ISOs|Perfiles, discos e ISOs)$'
        $tab = Wait-For { Find-One (Get-MainElement) 'TabItem' '^(Shared disks|Discos compartidos)$' } 5
        if ($tab -and -not (Test-On $tab)) { $null = Use-Element $tab }
        $new = Wait-For { Find-One (Get-MainElement) 'Button' '^\W*(New disk|Nuevo disco)\W*$' } 8
        $null = Use-Element $new
        $dlg = Wait-For $dialog 5
        $typed = $dlg -and (Set-Text (Find-One $dlg 'Edit') $name)
        $general = $dlg -and (Use-Element (Find-One $dlg 'RadioButton' '^General$'))
        $create = Wait-For { $d = & $dialog; if ($d) { $b = Find-One $d 'Button' '(Create disk|Crear disco)'; if ($b -and $b.Current.IsEnabled) { $b } } } 4
        $null = Use-Element $create
        $toast = Wait-For { (Get-Texts (Get-MainElement)) -match "(Disk|Disco) $esc (created|creado)" } 90 1000
        $listed = Wait-For { (Get-Texts (Get-MainElement)) -match "(^| \| )$esc( \| |$)" -and @(Invoke-GpuVMCli Get-GpuVMSharedDisk | Where-Object { $_.name -eq $name }).Count } 15 1000
        Pass R95 ($typed -and $toast -and $listed) "Library: $opened; dialog: $([bool]$dlg); name typed: $typed; General: $general; Create disk: $([bool]$create); toast: $([bool]$toast); listed: $([bool]$listed)"
    }
    finally {
        $d = & $dialog
        if ($d) { $null = Use-Element (Find-One $d 'Button' '^(Close|Cerrar|Cancel|Cancelar)$') }
        if (@(Invoke-GpuVMCli Get-GpuVMSharedDisk | Where-Object { $_.name -eq $name }).Count) {
            try { $null = Invoke-GpuVMCli Remove-GpuVMSharedDisk @{ Name = $name } -Confirms $name } catch { Write-Real "     removing the shared disk ${name}: $($_.Exception.Message)" }
        }
        $null = Open-Side '^(Home|Inicio)$'
    }
}

# ---------- requests: the time to answer, a second agent, the notification

function Get-Slider { Find-One (Get-MainElement) 'Slider' '^(Time to answer|Tiempo para responder)$' }

function Get-SliderValue($El) { $p = $null; if ($El -and $El.TryGetCurrentPattern([Windows.Automation.RangeValuePattern]::Pattern, [ref]$p)) { [int]$p.Current.Value } else { -1 } }

# The person's keys on the slider (it has no UI Automation value to set): Home, then Right $Index times.
function Set-SliderIndex([int]$Index) {
    $null = Show-Main
    $el = Get-Slider
    if (-not $el) { return $false }
    Show-Element $el
    try { $el.SetFocus() } catch { }
    Start-Sleep -Milliseconds 200
    [RealMore]::Press(0x24)
    for ($i = 0; $i -lt $Index; $i++) { [RealMore]::Press(0x27) }
    [bool](Wait-For { (Get-SliderValue (Get-Slider)) -eq $Index } 3)
}

function Get-AgentTimeout { try { [int](@(Invoke-GpuVMCli Get-GpuVMAgentSettings)[0].approvalTimeoutSec) } catch { -1 } }

function Restore-TimeToAnswer($S) {
    if ($null -eq $S.Slider) { return }
    $ok = (Wait-PersonQuiet 5 60) -and (Open-Settings $script:Tabs.Agents) -and (Set-SliderIndex $S.Slider.Index) -and (Wait-For { (Get-AgentTimeout) -eq $S.Slider.Seconds } 20 1000)
    if ($ok) { $S.Restore.Add("time to answer back to $($S.Slider.Seconds) s"); $S.Slider = $null }
    else { Write-Real "     the time to answer couldn't be put back to $($S.Slider.Seconds) s (now $(Get-AgentTimeout) s)" }
}

# Where Settings > Appearance shows the notices piece, as a fraction of the room it can move in (0 top, 1 bottom).
function Get-PieceFraction {
    $p = Find-One (Get-MainElement) '' '^(Status notices|Avisos de estado)$' '\bpl-piece\b'
    if (-not $p) { return $null }
    $s = [Windows.Automation.TreeWalker]::RawViewWalker.GetParent($p)
    if (-not $s -or $s.Current.ClassName -notmatch '\bpl-stage\b') { return $null }
    $pr = $p.Current.BoundingRectangle; $sr = $s.Current.BoundingRectangle
    if ($sr.Height -le $pr.Height) { return $null }
    [Math]::Round(($pr.Y - $sr.Y) / ($sr.Height - $pr.Height), 3)
}

# With no agent holding the machine, a click on the picture holds the mouse for games (the machine's "capture" mouse);
# Ctrl+Alt+Shift+C frees it.
function Test-GameMouse($S) {
    $vs = [Windows.Forms.SystemInformation]::VirtualScreen
    $all = "$($vs.Left),$($vs.Top),$($vs.Right),$($vs.Bottom)"
    $clicked = Click-Picture 0.5 0.5
    $held = if ($clicked) { Wait-For { $c = [RealMore]::Clip(); if ($c -ne $all) { $c } } 4 }
    $count = ([regex]::Matches((Get-ViewerLog $S.Vm), 'frees the mouse held for games')).Count
    $sent = Send-ViewerCombo 'C'
    $logged = Wait-For { ([regex]::Matches((Get-ViewerLog $S.Vm), 'frees the mouse held for games')).Count -gt $count } 5
    $free = Wait-For { [RealMore]::Clip() -eq $all } 3
    Pass R53 ($held -and -not $sent -and $logged -and $free) "$(if (-not $clicked) { "no click: $(Get-PictureCover); " })$(if ($sent) { "not sent: $sent; " })pointer held to $(if ($held) { $held } else { 'nothing' }); the viewer says it frees it: $([bool]$logged); after $([RealMore]::Clip()), whole desktop $all"
}

function Test-TimeToAnswer($S) {
    $S | Add-Member -NotePropertyName Slider -NotePropertyValue $null -Force
    $s2 = $null; $released = $false
    if (-not (Wait-PersonQuiet 5 60)) {
        foreach ($id in 'R53', 'R71', 'R74', 'R96', 'R97') { NotRun $id $script:CheckIds[$id] 'the mouse or keyboard was in use for a minute' }
        return
    }
    try {
        # The person's keys and drag in Settings: the time to answer at its minimum, the notices to the top.
        $agents = Open-Settings $script:Tabs.Agents
        $index = Get-SliderValue (Get-Slider)
        $seconds = Get-AgentTimeout
        if ($agents -and $index -ge 0) {
            $S.Slider = [pscustomobject]@{ Index = $index; Seconds = $seconds }
            $null = Set-SliderIndex 0
        }
        $min = Wait-For { (Get-AgentTimeout) -eq 60 } 20 1000

        # The notices stay where the person placed them: the agent's notch must show at that place on the picture.
        if (Read-Pref 'notices') {
            $null = Set-Pref $S 'notices' 'Notices over the picture'
            $piece = Wait-For { Find-One (Get-MainElement) '' '^(Status notices|Avisos de estado)$' '\bpl-piece\b' } 3
            if ($piece) { Show-Element $piece }
            $want = Wait-For { Get-PieceFraction } 3
            $o = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 120 } 140
            $intent = "Notch in place $($S.Tag)"
            $id = Start-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Sleep -Seconds 6'; intent = $intent }
            $n = Wait-Notch ([regex]::Escape($intent)) 8
            $v = Get-Viewer
            $got = if ($n -and $v -and $v.H -gt $n.H) { [Math]::Round(($n.Y - $v.Y) / ($v.H - $n.H), 3) }
            # The notch moves aside by the dock's height when they would overlap, a few hundredths of the picture.
            $ok = $null -ne $want -and $null -ne $got -and [Math]::Abs($got - $want) -le 0.08
            Pass R71 $ok "the person's place: $want of the height; the agent's notch: $got; open_viewer: $($o.Text); $(if ($n -and $v) { "notch y $($n.Y)+$($n.H), picture y $($v.Y)+$($v.H)" } else { "notch: $([bool]$n), viewer: $([bool]$v)" })"
            $null = Read-Tool $S.Mcp $id 20
            $null = Restore-Pref $S 'notices'
        }
        else { Pass R71 $false 'Settings > Appearance: where the notices show isn''t readable' }

        # A second agent asks for the machine the run's agent lends it; nobody answers.
        $o = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 120 } 140
        $null = Wait-For { Test-PictureOnScreen } 10
        $t = Invoke-Tool $S.Mcp 'release_machine' @{ machine = $S.Vm } 30
        $released = $t.Text -match 'Released'
        Test-GameMouse $S
        $s2 = Start-Mcp $S.Exe 'Real layer second' (Join-Path $S.Out 'mcp-second.log')
        $use = "Use (the machine )?'?$([regex]::Escape($S.Vm))|Usar (la m.quina )?'?$([regex]::Escape($S.Vm))"
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $m = Measure-Flash 'a request''s dock appearing' { Start-Tool $s2 'take_machine' @{ machine = $S.Vm; waitSeconds = 150; task = "Time to answer $($S.Tag)" } } 2500 -PictureChanges
        $dock = Wait-For { Find-Dock $use } 10
        Pass R97 ($released -and $dock) "release_machine: $($t.Text); dock: $(if ($dock) { Get-Texts $dock.Root } else { 'none' })"
        Pass R74 ($dock -and $m.Ok) $m.Detail
        $reply = Read-Tool $s2 $m.Result 160
        $secs = [int]$sw.Elapsed.TotalSeconds
        $gone = Wait-For { -not (Find-Dock $use) } 10
        Pass R96 ($min -and $dock -and (($reply.Text -match "didn't answer" -and $reply.Text -match 'withdrawn') -or $reply.Text -match 'expired without an answer|not answered') -and $secs -lt 120 -and $gone) "time to answer $(Get-AgentTimeout) s (was $seconds s); after $secs s: $($reply.Text); dock gone: $([bool]$gone)"
    }
    finally {
        if ($s2) { Stop-Mcp $s2 }
        if ($released) {
            $id = Start-Tool $S.Mcp 'take_machine' @{ machine = $S.Vm; waitSeconds = 150; task = 'GpuVM real layer' }
            $d = Wait-For { Find-Dock $use '^\W*(Allow|Permitir)\W*$' } 20 500
            if ($d) { $null = Use-Element $d.Button }
            $back = Read-Tool $S.Mcp $id 60
            if ($back.Text -notmatch 'You have') { Write-Real "     the run's agent didn't get the machine back: $($back.Text)" }
        }
        $null = Restore-Pref $S 'notices'
        Restore-TimeToAnswer $S
    }
}

# The toast is a window of the shell's (its text isn't readable through UI Automation): what sits in the bottom-right
# corner of the main monitor, above the taskbar.
function Test-ToastOnScreen {
    $wa = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    foreach ($dy in 70, 120) { if ([RealWin]::Describe([RealWin]::RootAt($wa.Right - 200, $wa.Bottom - $dy)) -match 'ShellExperienceHost.*CoreWindow') { return $true } }
    $false
}

# ---------- the picture back, with the person's two settings for it

function Test-PictureBack($S) {
    $set = @((Set-Pref $S 'last 30 s' 'Off'), (Set-Pref $S 'going Home' 'Disconnect it')) | Where-Object { $_ }
    # The person is typing in a window of their own when the agent brings the picture back: it comes in front, the
    # keyboard stays with them.
    $note = Start-AsPerson (Join-Path $env:SystemRoot 'System32\notepad.exe')
    $hNote = if ($note) { Wait-For { $note.Refresh(); if ($note.MainWindowHandle -ne [IntPtr]::Zero) { $note.MainWindowHandle } } 10 }
    $typing = $false
    if ($hNote) {
        $sb = Get-ScreenBounds
        $null = [RealMore]::MoveWindow($hNote, $sb.X + [int]($sb.Width / 2) - 450, $sb.Y + [int]($sb.Height / 2) - 300, 900, 600, $true)
        $typing = Wait-For { $null = [RealWin]::Front($hNote); [RealWin]::GetForegroundWindow() -eq $hNote } 5
    }
    try {
        $r = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 120 } 140
        $seen = Wait-For { Test-PictureOnScreen } 15
        if ($seen) { $S.ShownAt = Get-Date }
        $cover = if (-not $seen) { "; $(Get-PictureCover)" }
        $kept = $hNote -and [RealWin]::GetForegroundWindow() -eq $hNote
        $keyboard = [RealWin]::Foreground()
    }
    finally { if ($note) { Stop-Process -Id $note.Id -Force -ErrorAction SilentlyContinue } }
    $p = Wait-For { $x = Get-ViewerPicture; if (Test-LivePicture $x) { $x } } 15 1000
    if (-not $p) { $p = Get-ViewerPicture }
    Save-Bitmap $(if ($p) { $p.Bitmap }) 'viewer-back'
    Pass R22 ($r.Text -match 'now sees|already shows' -and $seen -and (Test-LivePicture $p) -and $typing -and $kept) ("{0}; hidden before: {6}; on screen: {1}; window capture {2}; Notepad had the keyboard before: {3}, after: {4}{5}" -f $r.Text, [bool]$seen, $(if ($p) { "dark {0:P0}, {1} colors, spread {2:N0}" -f $p.Dark, $p.Colors, $p.Spread } else { 'none' }), [bool]$typing, $keyboard, $cover, $S.Hidden)
    try {
        if ($set.Count -or -not (Wait-PersonQuiet 5 60)) {
            $why = if ($set.Count) { $set -join '; ' } else { 'the mouse or keyboard was in use for a minute' }
            foreach ($id in 'R52', 'R55', 'R76') { NotRun $id $script:CheckIds[$id] $why }
            return
        }
        $null = Wait-For { ((Get-Date) - $S.ShownAt).TotalSeconds -ge 6 } 10
        $null = Focus-Picture
        $sent = Send-ViewerCombo 'B'
        $n = Wait-Notch 'Turn on the last 30 s|Activa los .ltimos 30 s' 10
        $off = -not $sent -and $n -and $n.Text -match 'Turn on the last 30 s|Activa los .ltimos 30 s'
        Pass R52 ($S.ClipOnOk -and $off) "$($S.ClipOn); off: $(if ($sent) { "not sent: $sent" } else { "notch $($n.Text)" })"
        $null = Focus-Picture
        $v = Get-Viewer
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $m = Measure-Flash 'going Home from the picture' { Send-ViewerCombo 'H' } 2500
        $ended = Wait-For { -not (Get-Process -Id $v.Pid -ErrorAction SilentlyContinue) } 15 250
        Pass R55 ($v -and -not $m.Result -and $ended) "$(if ($m.Result) { "not sent: $($m.Result); " })viewer $($v.Pid) ended: $([bool]$ended) after $([int]$sw.Elapsed.TotalSeconds) s"
        Pass R76 ($m.Ok -and -not $m.Result) "$(if ($m.Result) { "not sent: $($m.Result); " })$($m.Detail)"
        $S.Hidden = $true
    }
    finally {
        $null = Restore-Pref $S 'going Home'
        $null = Restore-Pref $S 'last 30 s'
    }
}

# ---------- the tray

function Find-TrayItem($Menu, [string]$Pattern) { if ($Menu) { $Menu.Items | Where-Object { $_.Name -match $Pattern } | Select-Object -First 1 } }

# The icon where a person clicks it: next to the clock, or among the hidden icons once the arrow shows them.
function Show-TrayIcon {
    # The arrow of the hidden icons opens and closes them: they may still be closing from the last click, or be open.
    foreach ($try in 1..3) {
        Start-Sleep -Milliseconds 500
        $i = Get-TrayIcon
        if ($i -and $i.Area) { return $i }
        $c = [RealMore]::Chevron()
        if ($c -eq [IntPtr]::Zero) { return $i }
        $r = [RealWin]::Rect($c)
        [RealWin]::Click($r[0] + [int]($r[2] / 2), $r[1] + [int]($r[3] / 2))
        $i = Wait-For { $x = Get-TrayIcon; if ($x -and $x.Area) { $x } } 3
        if ($i) { return $i }
    }
    Get-TrayIcon
}

function Open-TrayMenu {
    $i = Show-TrayIcon
    if (-not $i -or -not $i.Area) { return $null }
    [RealMore]::RightClick($i.X, $i.Y)
    Wait-For { Get-TrayMenu } 4
}

function Test-Tray($S) {
    $app = Get-App
    $set = @((Set-Pref $S 'closing' 'Stay in the tray'), (Set-Pref $S 'machines on quit' 'Leave them on'), (Set-Pref $S 'prompts after quitting' 'Show them')) | Where-Object { $_ }
    $classes = @(Wait-For { $c = @([RealMore]::Classes([uint32]$app.Id) | Select-Object -Unique); if ($c -contains 'tray_icon_app') { $c } } 5)
    if (-not $classes.Count) { $classes = @([RealMore]::Classes([uint32]$app.Id) | Select-Object -Unique) }
    $hidden = @($classes | Where-Object { $_ -match '^(tray_icon_app|Tao Thread Event Target)$' -or $_ -like "$(Get-AppId)*" })
    Pass R93 ($hidden -contains 'tray_icon_app' -and $hidden -contains 'Tao Thread Event Target') ($hidden -join ', ')
    $menu = $null
    try {
        if ($set.Count -or -not (Wait-PersonQuiet 5 60)) {
            $why = if ($set.Count) { $set -join '; ' } else { 'the mouse or keyboard was in use for a minute' }
            foreach ($id in 'R88', 'R89', 'R90') { NotRun $id $script:CheckIds[$id] $why }
            return
        }
        $h = $app.Main
        $null = Show-Main
        $close = Find-One (Get-MainElement) '' '' '\bwin-close\b'
        $hid = (Use-Element $close) -and (Wait-For { -not [RealWin]::IsWindowVisible($h) } 8)
        $alive = [bool](Get-Process -Id $app.Id -ErrorAction SilentlyContinue)
        $icon = Show-TrayIcon
        Pass R88 ($hid -and $alive -and $icon -and $icon.Area) "hidden: $([bool]$hid); running: $alive; icon: $(if ($icon) { "$($icon.Area) at $($icon.X),$($icon.Y)" } else { 'none' })"

        $clicked = $icon -and $icon.Area
        if ($clicked) { [RealWin]::Click($icon.X, $icon.Y) }
        $back = Wait-For { [RealWin]::IsWindowVisible($h) -and -not [RealWin]::IsIconic($h) } 6
        $menu = Open-TrayMenu
        $names = if ($menu) { $menu.Names -join ', ' } else { 'no menu' }
        Pass R89 ($clicked -and $back -and (Find-TrayItem $menu '^(Open GpuVM|Abrir GpuVM)$') -and (Find-TrayItem $menu '^(Quit|Salir)$')) "left click brought it back: $([bool]$back); menu: $names"

        $quit = Find-TrayItem $menu '^(Quit|Salir)$'
        if ($quit) { [RealWin]::Click($quit.X, $quit.Y) } else { [RealMore]::Press(0x1B) }
        $menu = $null
        $gone = Wait-For { -not [RealWin]::IsWindowVisible($h) } 10
        Start-Sleep -Seconds 1
        $alive = [bool](Get-Process -Id $app.Id -ErrorAction SilentlyContinue)
        $menu = if ($quit) { Open-TrayMenu }
        $stop = Find-TrayItem $menu '^(Stop watching and quit|Dejar de vigilar y salir)$'
        $names = if ($menu) { $menu.Names -join ', ' } else { 'no menu' }
        if ($stop) { [RealWin]::Click($stop.X, $stop.Y) } elseif ($menu) { [RealMore]::Press(0x1B) }
        $menu = $null
        $ended = $stop -and (Wait-For { -not (Get-Process -Id $app.Id -ErrorAction SilentlyContinue) } 15)
        $again = $null
        if ($ended) { $null = Start-AsPerson (Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'); $again = Wait-For { $x = Get-App; if ($x -and $x.Main -ne [IntPtr]::Zero -and [RealWin]::IsWindowVisible($x.Main)) { $x } } 30 }
        Pass R90 ($quit -and $gone -and $alive -and $stop -and $ended -and $again) "Quit: window gone $([bool]$gone), GpuVM running $alive; menu then: $names; ended: $([bool]$ended); opened again: $(if ($again) { "pid $($again.Id)" } else { 'no' })"
    }
    finally {
        if ($menu) { [RealMore]::Press(0x1B) }
        if (-not (Get-App)) { $null = Start-AsPerson (Join-Path $env:ProgramFiles 'GpuVM\gpuvm.exe'); $null = Wait-For { Get-App } 30 }
        $a = Get-App
        if ($a -and -not [RealWin]::IsWindowVisible($a.Main)) { $null = [RealMore]::ShowWindow($a.Main, 9) }
        foreach ($n in 'closing', 'machines on quit', 'prompts after quitting') { $null = Restore-Pref $S $n }
    }
}

# ---------- the service, from Settings

function Get-ServiceText { [regex]::Match((Get-Texts (Get-MainElement)), '(Running|En marcha|Stopped|Detenido|Starting|Iniciando|Stopping|Deteniendo|Not installed|No instalado)[^|]*').Value }

# Set to Manual, a stopped service turns the whole window into its own page once the machine list is read again.
function Get-StoppedPage { [regex]::Match((Get-Texts (Get-MainElement)), 'The GpuVM service is (stopped|stopping)|El servicio de GpuVM (está detenido|se está deteniendo)').Value }

function Find-ServiceStart { Find-One (Get-MainElement) 'Button' '^(Start|Iniciar|Start service|Iniciar servicio)$' }

# How Windows starts the service, read from its registry key: 'auto', 'delayed-auto', 'demand' or 'disabled'.
function Get-ServiceStart {
    $k = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\GpuVM' -ErrorAction SilentlyContinue
    if (-not $k) { return $null }
    switch ([int]$k.Start) { 2 { if ($k.DelayedAutostart -eq 1) { 'delayed-auto' } else { 'auto' } } 3 { 'demand' } 4 { 'disabled' } default { $null } }
}

function Set-ServiceStart([string]$Mode) {
    $null = & sc.exe config GpuVM start= $Mode
    (Get-ServiceStart) -eq $Mode
}

function Test-ServiceStopStart($S) {
    $on = @(Get-Machines | Where-Object { [string]$_.state -ne 'Off' } | ForEach-Object name)
    if ($on.Count) { Pass R91 $false "machines still on: $($on -join ', ')"; return }
    $was = Read-Pref 'service'
    if (-not $was) { Pass R91 $false 'Settings > Service: the mode isn''t readable'; return }
    # With Windows, choosing Manual in GpuVM asks for administrator permission: the run, already elevated, changes
    # how Windows starts the service itself, GpuVM follows it, and the person's start mode is put back after.
    $start = Get-ServiceStart
    $withWindows = $start -match 'auto'
    $stopped = $false
    try {
        if ($withWindows -and -not ((Set-ServiceStart 'demand') -and (Wait-For { (Read-Pref 'service') -match 'With GpuVM|Con GpuVM' } 10 1000))) {
            Pass R91 $false "the service still starts with Windows after switching it to demand ($(Get-ServiceStart))"; return
        }
        $err = Set-Pref $S 'service' 'Manual'
        $stop = Wait-For { Find-One (Get-MainElement) 'Button' '^(Stop|Detener)$' } 5
        $stopped = Use-Element $stop
        $ui = Wait-For { $p = Get-StoppedPage; if ($p -match 'stopped|detenido') { $p } else { $t = Get-ServiceText; if ($t -match 'Stopped|Detenido') { $t } } } 60 1000
        $down = Wait-For { (Get-Service GpuVM).Status -eq 'Stopped' } 60 1000
        # The window may turn into the stopped page between finding Start and pressing it: found and pressed again then.
        $pressed = [bool](Wait-For { if ((Get-StoppedPage) -notmatch 'stopping|deteniendo') { $b = Find-ServiceStart; if ($b -and (Use-Element $b)) { $true } } } 15 1000)
        $up = Wait-For { (Get-Service GpuVM).Status -eq 'Running' } 60 1000
        $tab = $script:Tabs[$script:Prefs['service'][0]]
        $ui2 = Wait-For {
            $t = Get-ServiceText
            if ($t -match 'Running|En marcha') { $t }
            elseif (-not (Get-StoppedPage)) { $null = Open-Settings $tab; $t = Get-ServiceText; if ($t -match 'Running|En marcha') { $t } }
        } 30 1000
        Pass R91 (-not $err -and $stopped -and $ui -and $down -and $pressed -and $up -and $ui2) "$(if ($withWindows) { "started with Windows ($start), switched to demand for the check; " })$(if ($err) { "$err; " })Stop: GpuVM says '$ui', Windows $(if ($down) { 'Stopped' } else { (Get-Service GpuVM).Status }); Start pressed: $pressed, Windows $((Get-Service GpuVM).Status), GpuVM says '$ui2'"
    }
    finally {
        if ((Get-Service GpuVM).Status -ne 'Running') {
            $b = Find-ServiceStart
            if ($b) { $null = Use-Element $b }
            if (-not (Wait-For { (Get-Service GpuVM).Status -eq 'Running' } 40 1000)) { try { Start-Service GpuVM } catch { } }
        }
        $null = Restore-Pref $S 'service'
        if ($withWindows) {
            $back = (Set-ServiceStart $start) -and (Wait-For { (Read-Pref 'service') -match 'With Windows|Con Windows' } 10 1000)
            if ($back) { $S.Restore.Add("the service starts with Windows again ($start)") }
            else { Write-Real "     the service couldn't be set back to start with Windows ($start); now: $(Get-ServiceStart)" }
        }
        $null = Open-Side '^(Home|Inicio)$'
    }
}

function Test-AppAtEnd($S) {
    $app = Get-App
    $captions = if ($app) { [RealMore]::Captioned([uint32]$app.Id) } else { -1 }
    $responds = $app -and $app.Process.Responding
    Pass R79 ($captions -eq 0 -and $responds) "captioned windows: $captions; responds: $([bool]$responds)"
}
