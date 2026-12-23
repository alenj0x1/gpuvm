# What the agent does inside the machine's Windows, what keeps the machine's Windows apart (its own password), and
# games mode as it lands in the machine's Windows.

$script:CheckIds['R30'] = 'agent tools: Notepad started with run is in front'
$script:CheckIds['R31'] = 'agent tools: type, key (select all) and act (save) put the typed text in Notepad''s file, replacing the earlier text'
$script:CheckIds['R32'] = 'agent tools: ui_tree lists Notepad''s text box and ui_invoke setValue changes its text'
$script:CheckIds['R33'] = 'agent tools: a right click opens a context menu that ui_tree lists'
$script:CheckIds['R34'] = 'agent tools: ui_invoke on a menu opens its dialog, and Escape closes it'
$script:CheckIds['R35'] = 'agent tools: key with repeat 3 presses the key three times'
$script:CheckIds['R36'] = 'agent tools: scroll, and act with a click and a scroll, move the text out of sight'
$script:CheckIds['R37'] = 'agent tools: Paint started with run is in front, and drag with strokes, with toX/toY and with a path draws in it'
$script:CheckIds['R38'] = 'agent tools: a double click on a desktop file opens it'
$script:CheckIds['R39'] = 'agent tools: run with shell cmd starts in cwd'
$script:CheckIds['R40'] = 'agent tools: send_file, allowed on the dock, puts the file in Desktop\Received with its content'
$script:CheckIds['R41'] = 'agent tools: send_file of a folder brings every file of it with its content'
$script:CheckIds['R42'] = 'agent tools: winget works for the agent and has no msstore source'
$script:CheckIds['R43'] = 'agent tools: the agent''s work is recorded for the machine (saved, or being written by its viewer)'
$script:CheckIds['R80'] = 'games mode: applied with a restart, the disposable is back on and still there'
$script:CheckIds['R81'] = 'games mode in Windows: NVIDIA''s nvapi is kept as nvapi64_orig.dll and NGXCore points to HostDriverStore'
$script:CheckIds['R82'] = 'games mode in Windows: NVIDIA''s OpenGL and Vulkan files are kept (64 and 32 bit) and OpenGL draws on the NVIDIA GPU'
$script:CheckIds['R83'] = 'games mode in Windows: straight to the GPU (pairing off) and the processors always awake'
$script:CheckIds['R84'] = 'games mode in Windows: games.json follows NVIDIA updates, and the firewall rule blocks the updater only when they are off (no restart)'
$script:CheckIds['R85'] = 'games mode off: NVIDIA''s own files are back and nothing of games mode is left'
$script:CheckIds['R86'] = 'the machine''s copy of Windows got a password of its own when it was made'
$script:CheckIds['R87'] = 'the password isn''t in the registry as plain text, and the machine still signs in by itself'

# ---------- guest helpers

function Invoke-Guest($S, [string]$Command, [double]$Seconds = 90, [string]$Intent = '') {
    $a = @{ machine = $S.Vm; command = $Command }
    if ($Intent) { $a.intent = $Intent }
    Invoke-Tool $S.Mcp 'run' $a $Seconds
}

# The agent's screenshot as a bitmap with its size.
function Get-AgentShot($S, [hashtable]$Extra = @{}) {
    $a = @{ machine = $S.Vm; format = 'png' }
    foreach ($k in $Extra.Keys) { $a[$k] = $Extra[$k] }
    $r = Invoke-Tool $S.Mcp 'screenshot' $a 60
    $m = [regex]::Match($r.Text, '(\d+)x(\d+) \(desktop')
    $img = @($r.Images | Where-Object mimeType -eq 'image/png') | Select-Object -First 1
    $bmp = if ($img) { [Drawing.Bitmap]::new([IO.MemoryStream]::new([Convert]::FromBase64String($img.data))) }
    [pscustomobject]@{ Text = $r.Text; Bitmap = $bmp; W = $(if ($m.Success) { [int]$m.Groups[1].Value } else { 0 }); H = $(if ($m.Success) { [int]$m.Groups[2].Value } else { 0 }) }
}

# Share of dark (0) or light (1) pixels in a box of a screenshot given as fractions of it.
function Get-ShotTone($Shot, [int]$Which, [double]$X, [double]$Y, [double]$W, [double]$H) {
    if (-not $Shot.Bitmap) { return -1 }
    $b = $Shot.Bitmap
    ([RealMore]::Tones($b, [int]($b.Width * $X), [int]($b.Height * $Y), [int]($b.Width * $W), [int]($b.Height * $H)))[$Which]
}

# Text in any gray in a box: a scaled screenshot turns thin dark glyphs into light grays a darkness threshold misses.
function Get-Ink($Shot, [double]$X, [double]$Y, [double]$W, [double]$H) { $l = Get-ShotTone $Shot 1 $X $Y $W $H; if ($l -lt 0) { -1 } else { 1 - $l } }

# The window in front in the machine (ui_tree's first lines), once it matches. What Windows puts in front by itself
# (a notification banner, Windows Security saying a copy's antivirus is out of date) is set aside, as an agent would.
function Wait-GuestWindow($S, [string]$Pattern, [double]$Seconds = 25) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        $t = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 5 } 30).Text
        if ($t -match $Pattern) { return $t }
        $banner = $t -match '(?m)^\S+ window "(Nueva notificaci|New notification)'
        $app = $t -match '(?m)^\S+ window "(Seguridad de Windows|Windows Security|Microsoft Store)"'
        if ($banner -or $app) {
            Write-Real "     Windows put $(if ($app) { "'$($Matches[1])'" } else { 'a notification' }) in front in the machine: set aside"
            if ($banner) { $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'escape' } 30 }
            $names = ($Pattern -split '\|' | ForEach-Object { "'" + ($_ -replace "'", "''") + "'" }) -join ', '
            $null = Invoke-Guest $S "Stop-Process -Name SecHealthUI, WinStore.App -Force -ErrorAction SilentlyContinue; `$w = New-Object -ComObject WScript.Shell; foreach (`$n in $names) { if (`$w.AppActivate(`$n)) { break } }" 30
        }
        Start-Sleep -Milliseconds 700
    } while ((Get-Date) -lt $deadline)
    $t
}

# Notepad's Save and Select all follow the machine's display language (Spanish: Ctrl+G saves, Ctrl+E selects all).
function Get-GuestKeys($S) {
    if (-not $S.PSObject.Properties['GuestKeys']) {
        $t = (Invoke-Guest $S '(Get-UICulture).TwoLetterISOLanguageName' 60).Text
        $es = $t -match '(?m)^es\s*$'
        $S | Add-Member -NotePropertyName GuestKeys -NotePropertyValue ([pscustomobject]@{ Save = $(if ($es) { 'ctrl+g' } else { 'ctrl+s' }); All = $(if ($es) { 'ctrl+e' } else { 'ctrl+a' }) })
    }
    $S.GuestKeys
}

# The Save dialog's path autocomplete can take an Enter; a dialog that opened slowly may have missed the typed path,
# and then its File name box is filled and Save pressed through UI Automation, as an agent would.
function Complete-SaveDialog($S, [string]$Path) {
    for ($i = 0; $i -lt 3; $i++) {
        $front = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 120 } 30).Text
        if ($front -notmatch '(?m)^\S+ window "(Guardar como|Save As)"') { return }
        $name = [regex]::Match($front, '(?m)^(\S+) (edit|combobox) "(Nombre|File name)[^"]*"[^\n]*setValue')
        if ($name.Success) {
            $null = Invoke-Tool $S.Mcp 'ui_invoke' @{ machine = $S.Vm; id = $name.Groups[1].Value; action = 'setValue'; value = $Path } 60
            $save = [regex]::Match($front, '(?m)^(\S+) button "(Guardar|Save)"')
            if ($save.Success) { $null = Invoke-Tool $S.Mcp 'ui_invoke' @{ machine = $S.Vm; id = $save.Groups[1].Value; action = 'invoke' } 60; Start-Sleep -Milliseconds 1500; continue }
        }
        $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'enter'; delayMs = 1500 } 30
    }
}

function Close-GuestApps($S) { $null = Invoke-Guest $S 'Stop-Process -Name notepad, mspaint -Force -ErrorAction SilentlyContinue' 60 }

function Get-GuestHome($S) {
    if (-not $S.PSObject.Properties['GuestHome']) {
        $m = [regex]::Match((Invoke-Guest $S '$env:USERPROFILE' 60).Text, '--- stdout ---\n([^\r\n]+)')
        $S | Add-Member -NotePropertyName GuestHome -NotePropertyValue $(if ($m.Success) { $m.Groups[1].Value.Trim() } else { 'C:\Users\agent' })
    }
    $S.GuestHome
}

# read_file answers "<path> (N bytes):" and then the content; only the content counts.
function Get-FileBody([string]$Reply) { if ($Reply -match '(?s)^[^\n]*\(\d+ bytes\):\r?\n(.*)$') { $Matches[1] } else { '' } }

# ---------- the agent's tools

function Test-AgentTools($S) {
    $tag = "t$($S.Tag)"
    $notepad = 'Notepad|Bloc de notas'
    $keys = Get-GuestKeys $S
    $home_ = Get-GuestHome $S
    $steps = [ordered]@{
        notepad = {
            $null = Invoke-Guest $S 'Start-Process notepad' 30 'Opening Notepad'
            $t = Wait-GuestWindow $S $notepad
            Pass R30 ($t -match $notepad) (($t -split "`n" | Select-Object -First 2) -join ' / ')
            $null = Invoke-Tool $S.Mcp 'type' @{ machine = $S.Vm; text = "$tag-one"; intent = 'Typing' } 60
            $k = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = $keys.All; delayMs = 300 } 60
            $y = Invoke-Tool $S.Mcp 'type' @{ machine = $S.Vm; text = "$tag-typed"; delayMs = 300 } 60
            $file = "$home_\Desktop\$tag-notepad.txt"
            $a = Invoke-Tool $S.Mcp 'act' @{ machine = $S.Vm; intent = 'Saving'; actions = @(@{ type = 'key'; keys = $keys.Save }, @{ type = 'wait'; ms = 2000 }, @{ type = 'type'; text = $file }, @{ type = 'key'; keys = 'enter' }, @{ type = 'wait'; ms = 1500 }) } 90
            Complete-SaveDialog $S $file
            $body = Get-FileBody (Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\$tag-notepad.txt" } 60).Text
            Pass R31 ($k.Text -match '^Done' -and $y.Text -match '^Done' -and $a.Text -match 'Done 5 of 5' -and $body -match "$tag-typed" -and $body -notmatch "$tag-one") "key: $($k.Text); type: $($y.Text); act: $($a.Text); file: $body"
            $tree = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 80 } 30).Text
            $edit = [regex]::Match($tree, '(?m)^(\S+) (edit|document) "[^"\n]*"[^\n]*setValue')
            $set = if ($edit.Success) { Invoke-Tool $S.Mcp 'ui_invoke' @{ machine = $S.Vm; id = $edit.Groups[1].Value; action = 'setValue'; value = "$tag-set"; intent = 'Setting the text' } 60 }
            $null = Invoke-Tool $S.Mcp 'act' @{ machine = $S.Vm; actions = @(@{ type = 'key'; keys = 'ctrl+end' }, @{ type = 'type'; text = '!' }, @{ type = 'key'; keys = $keys.Save }, @{ type = 'wait'; ms = 1500 }) } 60
            $body = Get-FileBody (Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\$tag-notepad.txt" } 60).Text
            Pass R32 ($tree -match $notepad -and $tree -match "$tag-notepad" -and $edit.Success -and $set.Text -match '^Done' -and $body -match "$tag-set") "tree: $(($tree -split "`n" | Select-Object -First 3) -join ' / '); text box: $($edit.Value); ui_invoke: $($set.Text); file: $body"
            Close-GuestApps $S
        }
        menus = {
            $null = Invoke-Guest $S 'Start-Process notepad' 30
            $null = Wait-GuestWindow $S $notepad
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'win+up'; delayMs = 1000 } 30
            $a = Get-AgentShot $S
            $c = Invoke-Tool $S.Mcp 'click' @{ machine = $S.Vm; x = [int]($a.W / 2); y = [int]($a.H / 2); button = 'right'; delayMs = 800 } 60
            $b = Get-AgentShot $S
            # The menu opens below and right of the click: its box covers that part of the blank page.
            $changed = if ($a.Bitmap -and $b.Bitmap) { [RealMore]::Changed($a.Bitmap, $b.Bitmap, [int]($a.Bitmap.Width * 0.51), [int]($a.Bitmap.Height * 0.51), [int]($a.Bitmap.Width * 0.12), [int]($a.Bitmap.Height * 0.2)) } else { -1 }
            $tree = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 120 } 30).Text
            $listed = $tree -match '(?m)^\S+ (menu|menuitem) "(Undo|Deshacer|Cut|Cortar|Select All|Seleccionar todo|Paste|Pegar)'
            Pass R33 ($c.Text -match '^Done' -and $changed -ge 0.3 -and $listed) ("{0}; {1:P0} of the box below the click changed; ui_tree lists the menu: {2}" -f $c.Text, $changed, $listed)
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'escape'; delayMs = 500 } 30
            $tree = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; maxNodes = 150 } 30).Text
            $help = [regex]::Match($tree, '(?m)^(\S+) \S+ "(Help|Ayuda)"').Groups[1].Value
            $e = if ($help) { (Invoke-Tool $S.Mcp 'ui_invoke' @{ machine = $S.Vm; id = $help; action = 'expand' } 60).Text } else { 'no Help menu in ui_tree' }
            $tree = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 200 } 30).Text
            $about = [regex]::Match($tree, '(?m)^(\S+) \S+ "(About Notepad|Acerca del? Bloc de notas)"').Groups[1].Value
            $i = if ($about) { (Invoke-Tool $S.Mcp 'ui_invoke' @{ machine = $S.Vm; id = $about; action = 'invoke' } 60).Text } else { "no About item ($e)" }
            $dlg = Wait-GuestWindow $S '(?m)^\S+ (window|pane) "(About Notepad|Acerca del? Bloc de notas)"' 15
            $opened = $dlg -match 'About Notepad|Acerca del? Bloc de notas'
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'escape'; delayMs = 800 } 30
            $after = Wait-GuestWindow $S '^(?![\s\S]*(About Notepad|Acerca del? Bloc de notas))' 10
            $closed = $after -notmatch 'About Notepad|Acerca del? Bloc de notas'
            Pass R34 ($i -match '^Done' -and $opened -and $closed) "expand: $e; invoke: $i; dialog opened: $opened; closed after Escape: $closed"
            Close-GuestApps $S
        }
        repeat = {
            $null = Invoke-Tool $S.Mcp 'write_file' @{ machine = $S.Vm; path = "Desktop\$tag-rep.txt"; content = 'abcdef' } 60
            $null = Invoke-Guest $S "Start-Process notepad -ArgumentList '$home_\Desktop\$tag-rep.txt'" 30
            $null = Wait-GuestWindow $S "$tag-rep"
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'ctrl+end' } 30
            $t = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'backspace'; repeat = 3; delayMs = 300 } 30
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = $keys.Save; delayMs = 1200 } 30
            $body = Get-FileBody (Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\$tag-rep.txt" } 60).Text
            Pass R35 ($t.Text -match '^Done' -and $body -match '^abc\s*$') "key: $($t.Text); file: '$body'"
            Close-GuestApps $S
        }
        scroll = {
            $lines = @(1..60 | ForEach-Object { '@' * 70 }) + @(1..300 | ForEach-Object { '' })
            $null = Invoke-Tool $S.Mcp 'write_file' @{ machine = $S.Vm; path = "Desktop\$tag-long.txt"; content = ($lines -join "`r`n") } 60
            $null = Invoke-Guest $S "Start-Process notepad -ArgumentList '$home_\Desktop\$tag-long.txt'" 30
            $null = Wait-GuestWindow $S "$tag-long"
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'win+up'; delayMs = 1000 } 30
            $a = Get-AgentShot $S
            $x = [int]($a.W / 2); $y = [int]($a.H / 2)
            $t1 = Invoke-Tool $S.Mcp 'scroll' @{ machine = $S.Vm; x = $x; y = $y; dy = 30; delayMs = 800; intent = 'Scrolling' } 60
            $b = Get-AgentShot $S
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'ctrl+home'; delayMs = 800 } 30
            $c = Get-AgentShot $S
            $t2 = Invoke-Tool $S.Mcp 'act' @{ machine = $S.Vm; delayMs = 800; actions = @(@{ type = 'click'; x = $x; y = $y }, @{ type = 'scroll'; x = $x; y = $y; dy = 30 }) } 60
            $d = Get-AgentShot $S
            $ink = @($a, $b, $c, $d | ForEach-Object { Get-Ink $_ 0.1 0.25 0.4 0.35 })
            $ok = $t1.Text -match '^Done' -and $t2.Text -match 'Done 2 of 2' -and $ink[0] -gt 0.02 -and $ink[1] -lt $ink[0] / 2 -and $ink[2] -gt 0.02 -and $ink[3] -lt $ink[2] / 2
            Pass R36 $ok ("scroll: {0}; text {1:P1} -> {2:P1}; act: {3}; text {4:P1} -> {5:P1}" -f $t1.Text, $ink[0], $ink[1], $t2.Text, $ink[2], $ink[3])
            Close-GuestApps $S
        }
        paint = {
            $null = Invoke-Guest $S 'Start-Process mspaint' 30 'Opening Paint'
            $t = Wait-GuestWindow $S 'Paint'
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'win+up'; delayMs = 1000 } 30
            $a = Get-AgentShot $S
            $strokes = [Collections.Generic.List[object]]::new()
            foreach ($f in 0.34, 0.38, 0.42, 0.46) { $strokes.Add(@(@([int]($a.W * 0.12), [int]($a.H * $f)), @([int]($a.W * 0.28), [int]($a.H * $f)))) }
            $d1 = Invoke-Tool $S.Mcp 'drag' @{ machine = $S.Vm; strokes = $strokes; intent = 'Drawing lines' } 60
            $b = Get-AgentShot $S
            $d2 = Invoke-Tool $S.Mcp 'drag' @{ machine = $S.Vm; x = [int]($a.W * 0.12); y = [int]($a.H * 0.56); toX = [int]($a.W * 0.28); toY = [int]($a.H * 0.56) } 60
            $c = Get-AgentShot $S
            $path = [Collections.Generic.List[object]]::new()
            for ($i = 0; $i -le 8; $i++) { $path.Add(@([int]($a.W * (0.12 + 0.02 * $i)), [int]($a.H * $(if ($i % 2) { 0.70 } else { 0.62 })))) }
            $d3 = Invoke-Tool $S.Mcp 'drag' @{ machine = $S.Vm; path = $path } 60
            $d = Get-AgentShot $S
            $strokesDrawn = (Get-ShotTone $b 0 0.1 0.3 0.2 0.2) - (Get-ShotTone $a 0 0.1 0.3 0.2 0.2)
            $lineDrawn = (Get-ShotTone $c 0 0.13 0.55 0.14 0.02) - (Get-ShotTone $b 0 0.13 0.55 0.14 0.02)
            $zigzag = (Get-ShotTone $d 0 0.12 0.61 0.16 0.10) - (Get-ShotTone $c 0 0.12 0.61 0.16 0.10)
            $ok = $t -match 'Paint' -and "$($d1.Text)$($d2.Text)$($d3.Text)" -match '^Done.*Done.*Done' -and $strokesDrawn -gt 0.005 -and $lineDrawn -gt 0.02 -and $zigzag -gt 0.008
            Save-Bitmap $d.Bitmap 'agent-paint'
            Pass R37 $ok ("in front: {0}; strokes +{1:P1} dark, toX/toY +{2:P1}, path +{3:P1}" -f [bool]($t -match 'Paint'), $strokesDrawn, $lineDrawn, $zigzag)
            Close-GuestApps $S
        }
        'double click' = {
            $null = Invoke-Tool $S.Mcp 'write_file' @{ machine = $S.Vm; path = "Desktop\$tag-dbl.txt"; content = "$tag-dbl" } 60
            $null = Invoke-Tool $S.Mcp 'key' @{ machine = $S.Vm; keys = 'win+d'; delayMs = 1500 } 30
            # Explorer can take a while to come to the front and to draw a new icon.
            $deadline = (Get-Date).AddSeconds(20)
            do {
                $null = Get-AgentShot $S
                $tree = (Invoke-Tool $S.Mcp 'ui_tree' @{ machine = $S.Vm; interactiveOnly = $false; maxNodes = 400 } 30).Text
                $m = [regex]::Match($tree, "(?m)^\S+ \S+ ""[^""\n]*$tag-dbl[^""\n]*""[^\n]*centre \((\d+), (\d+)\)")
                if ($m.Success) { break }
                $front = ($tree -split "`n" | Select-Object -First 2) -join ' / '
                Write-Real "     the file isn't on the desktop yet: $front"
                Start-Sleep -Milliseconds 700
            } while ((Get-Date) -lt $deadline)
            if (-not $m.Success) { Pass R38 $false "the file isn't in the desktop's ui_tree after 20 s: $front"; return }
            $t = Invoke-Tool $S.Mcp 'click' @{ machine = $S.Vm; x = [int]$m.Groups[1].Value; y = [int]$m.Groups[2].Value; count = 2; delayMs = 1500 } 60
            $w = Wait-GuestWindow $S "$tag-dbl[^\n]*($notepad)"
            Pass R38 ($t.Text -match '^Done' -and $w -match "$tag-dbl[^\n]*($notepad)") "$($t.Text); $(($w -split "`n" | Select-Object -First 2) -join ' / ')"
            Close-GuestApps $S
        }
        cwd = {
            $t = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'cd'; shell = 'cmd'; cwd = 'C:\Windows\System32' } 60
            Pass R39 ($t.Text -match 'Exit code 0' -and $t.Text -match '(?mi)^C:\\Windows\\System32\s*$') ($t.Text -replace '\s+', ' ')
        }
        'send_file' = {
            $src = Join-Path ([IO.Path]::GetTempPath()) "$tag-send.txt"
            [IO.File]::WriteAllText($src, "$tag-sent")
            $dir = Join-Path ([IO.Path]::GetTempPath()) "$tag-dir"
            try {
                $id = Start-Tool $S.Mcp 'send_file' @{ machine = $S.Vm; hostPath = $src; reason = "Real layer $tag send" }
                $d = Wait-For { Find-Dock "$tag send" '^\W*(Allow|Permitir)\W*$' } 20 500
                $allowed = $d -and (Use-Element $d.Button)
                $t = Read-Tool $S.Mcp $id 90
                $r = Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\Received\$tag-send.txt" } 60
                Pass R40 ($allowed -and $t.Text -match 'Copied to .* \(\d+ bytes, checked\)' -and (Get-FileBody $r.Text) -match "$tag-sent") "allowed on the dock: $([bool]$allowed); send_file: $($t.Text); in the machine: $($r.Text)"

                New-Item -ItemType Directory -Force (Join-Path $dir 'sub') | Out-Null
                $files = [ordered]@{ 'a.txt' = "$tag-a"; 'b.txt' = "$tag-b"; 'sub\c.txt' = "$tag-c" }
                foreach ($k in $files.Keys) { [IO.File]::WriteAllText((Join-Path $dir $k), $files[$k]) }
                $id = Start-Tool $S.Mcp 'send_file' @{ machine = $S.Vm; hostPath = $dir; reason = "Real layer $tag folder" }
                $d = Wait-For { Find-Dock "$tag folder" '^\W*(Allow|Permitir)\W*$' } 20 500
                $allowed = $d -and (Use-Element $d.Button)
                $t = Read-Tool $S.Mcp $id 120
                $inside = [regex]::Match($t.Text, 'Copied to (.+?) in ').Groups[1].Value
                if (-not $inside) { $inside = "Desktop\Received\$tag-dir" }
                $cmd = '$p = ''{0}''; if (-not [IO.Path]::IsPathRooted($p)) {{ $p = Join-Path $env:USERPROFILE $p }}; Get-ChildItem -LiteralPath $p -Recurse -File | ForEach-Object {{ $_.FullName.Substring($p.Length).TrimStart(''\'') + ''='' + (Get-Content -LiteralPath $_.FullName -Raw) }}' -f $inside.Replace("'", "''")
                $got = (Invoke-Guest $S $cmd 60).Text
                $missing = @($files.Keys | Where-Object { -not $got.Contains("$_=$($files[$_])") })
                Pass R41 ($allowed -and $t.Text -match 'Copied to' -and -not $missing.Count) "allowed: $([bool]$allowed); send_file: $($t.Text); missing: $($missing -join ', ')"
            }
            finally { Remove-Item -LiteralPath $src, $dir -Recurse -Force -ErrorAction SilentlyContinue }
        }
        winget = {
            $v = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'winget --version; exit $LASTEXITCODE'; timeoutSeconds = 120 } 150
            $l = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'winget source list | Out-String -Width 200'; timeoutSeconds = 120 } 150
            Pass R42 ($v.Text -match 'Exit code 0' -and $v.Text -match 'v\d+\.\d+' -and $l.Text -match '(?m)^winget\b' -and $l.Text -notmatch 'msstore') "version: $($v.Text -replace '\s+', ' '); sources: $($l.Text -replace '\s+', ' ')"
        }
        recording = {
            $videos = Join-Path ([Environment]::GetFolderPath('MyVideos')) "GpuVM\$($S.Vm)"
            $saved = @(Get-ChildItem -LiteralPath $videos -File -Filter *.mp4 -ErrorAction SilentlyContinue)
            # The viewer holds the file it records into (a .part in its AppContainer folder) open while it writes.
            $since = (Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Sort-Object StartTime | Select-Object -First 1).StartTime
            $dirs = @(Get-ChildItem -LiteralPath (Join-Path $env:LOCALAPPDATA 'Packages') -Directory -Filter 'gpuvm.viewer.*' -ErrorAction SilentlyContinue | ForEach-Object { Join-Path $_.FullName 'AC\Viewer\Captures'; Join-Path $_.FullName 'AC\Viewer\Temp' })
            $writing = @(foreach ($d in $dirs) {
                Get-ChildItem -LiteralPath $d -File -Filter *.part -ErrorAction SilentlyContinue | Where-Object {
                    $f = $_; $held = $false
                    try { [IO.File]::Open($f.FullName, 'Open', 'Read', 'ReadWrite, Delete').Dispose() } catch { $held = $true }
                    $held -and $since -and $f.CreationTime -ge $since.AddSeconds(-5)
                }
            })
            Pass R43 ($saved.Count -or $writing.Count) $(if ($saved.Count) { "saved: $($saved[0].Name)" } elseif ($writing.Count) { "being written: $($writing[0].Name) since $($writing[0].CreationTime.ToString('HH:mm:ss'))" } else { "nothing in Videos\GpuVM\$($S.Vm) and no capture held open by the viewer" })
        }
    }
    foreach ($name in $steps.Keys) {
        try { & $steps[$name] }
        catch { Write-Real "     agent tools '$name' stopped: $($_.Exception.Message) ($($_.InvocationInfo.ScriptLineNumber))"; try { Close-GuestApps $S } catch { } }
    }
}

# ---------- the machine's own password

function Test-GuestSecurity($S) {
    $t = (Invoke-Guest $S @'
$w = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
$u = Get-LocalUser -Name $w.DefaultUserName -ErrorAction SilentlyContinue
"USER=" + $w.DefaultUserName
"AUTO=" + $w.AutoAdminLogon
"PLAIN=" + [bool]$w.DefaultPassword
"SETAGO=" + [int]((Get-Date) - $u.PasswordLastSet).TotalMinutes
'@ 60 'Checking the machine''s password').Text
    $ago = Get-Line $t 'SETAGO'
    $runMinutes = [int]((Get-Date) - $S.Started).TotalMinutes + 2
    Pass R86 ($ago -match '^\d+$' -and [int]$ago -le $runMinutes) "password of $(Get-Line $t 'USER') set $ago min ago; this run started $runMinutes min ago"
    Pass R87 ((Get-Line $t 'PLAIN') -eq 'False' -and (Get-Line $t 'AUTO') -eq '1') "DefaultPassword in the registry: $(Get-Line $t 'PLAIN'); AutoAdminLogon: $(Get-Line $t 'AUTO')"
}

# ---------- games mode

$script:GamesProbe = @'
$s32 = "$env:SystemRoot\System32"
$nv = Get-ChildItem "$s32\HostDriverStore\FileRepository" -Directory -ErrorAction SilentlyContinue | Where-Object { Test-Path (Join-Path $_.FullName 'nvoglv64.dll') } | Select-Object -First 1
"NVSTORE=" + [bool]$nv
"NVAPI_ORIG=" + (Test-Path "$s32\nvapi64_orig.dll")
"GL64_KEPT=" + [bool]($nv -and (Test-Path (Join-Path $nv.FullName 'nvoglv64_nv.dll')))
"GL32_KEPT=" + [bool]($nv -and (Test-Path (Join-Path $nv.FullName 'nvoglv32_nv.dll')))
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

# What only an administrator of the machine sees (the agent's protected folder, the power scheme, the firewall), read
# as SYSTEM through GpuVM's host.
$script:GamesSystemProbe = @'
$ProgressPreference = 'SilentlyContinue'
"GAMES=" + ((Get-Content 'C:\ProgramData\GpuVM\Agent\games.json' -Raw -ErrorAction SilentlyContinue) -replace '\s', '')
$schemes = 'HKLM:\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes'
$active = (Get-ItemProperty $schemes).ActivePowerScheme
$idle = Get-ItemProperty "$schemes\$active\54533251-82be-4824-96c1-47b60b740d00\5d76a2ca-e8c0-402f-a133-2158492d58ad" -ErrorAction SilentlyContinue
"AWAKE=" + ($idle.ACSettingIndex -eq 1 -and $idle.DCSettingIndex -eq 1)
"RULE=" + [bool]((& netsh advfirewall firewall show rule name=GpuVM-NVIDIA-updates verbose 2>&1) -match 'nvngx_update')
'@

function Read-Probe([string]$Text) {
    $o = @{}
    foreach ($l in ($Text -split "`r?`n")) { if ($l -match '^([A-Z0-9_]+)=(.*)$') { $o[$Matches[1]] = $Matches[2].Trim() } }
    $o
}

# The machine's games state: what the agent's session sees (retried while Windows is still starting after a restart)
# and what only SYSTEM sees.
function Get-GamesState($S, [double]$Seconds = 300) {
    $deadline = (Get-Date).AddSeconds($Seconds); $t = ''
    do {
        $r = Invoke-Guest $S $script:GamesProbe 120 'Checking games mode'
        $t = $r.Text
        if (-not $r.Error -and $t -match 'GM-END') { break }
        Start-Sleep -Seconds 5
    } while ((Get-Date) -lt $deadline)
    $o = Read-Probe $t
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script:GamesSystemProbe))
    $ask = @{ file = 'WindowsPowerShell/v1.0/powershell.exe'; args = @('-NoProfile', '-NonInteractive', '-EncodedCommand', $enc); timeoutMs = 60000 } | ConvertTo-Json -Compress
    $out = & (Join-Path $env:ProgramFiles 'GpuVM\gpuvm-host.exe') hcs ask $S.Vm sys.exec $ask --timeout 75 2>&1 | Out-String
    $sys = try { $j = $out | ConvertFrom-Json; if ($j.ok) { [string]$j.result.result.stdout } else { $out } } catch { $out }
    $p = Read-Probe $sys
    foreach ($k in 'GAMES', 'AWAKE', 'RULE') { $o[$k] = $p[$k] }
    $o
}

function Format-Probe($P) { ($P.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ', ' }

# Games mode is the person's to change (the console refuses it): the machine page's Games options, through UI Automation.
$script:GamesRows = @{
    games = '^(Windows as it comes|Windows tal como viene|Windows in the machine set up for games|Windows en la m.quina preparado para juegos)'
    updates = '^(NVIDIA updates|Actualizaciones de NVIDIA)$'
}

function Open-MachinePage($S) {
    $null = Open-Side '^(Home|Inicio)$'
    $null = Show-Main
    $row = Wait-For { Find-One (Get-MainElement) 'Button' "^$([regex]::Escape($S.Vm))(\s|,|$)" '\bside-item\b' } 10
    if (-not (Use-Element $row)) { return $false }
    $null = Wait-For { $r = Find-One (Get-MainElement) 'Button' "^$([regex]::Escape($S.Vm))(\s|,|$)" '\bside-item\b'; $r -and $r.Current.ClassName -match '\bactive\b' } 8
    $null = Use-Element (Wait-For { Find-One (Get-MainElement) 'TabItem' '^(Machine|M.quina)$' } 8)
    [bool](Wait-For { Find-One (Get-MainElement) '' $script:GamesRows.games } 8)
}

# The On or Off of an option: the first one after the option's title, in reading order.
function Find-GamesChoice([string]$Row, [bool]$On) {
    $choice = if ($On) { '^(On|Activado)$' } else { '^(Off|Desactivado)$' }
    $seen = $false
    foreach ($e in (Get-AllUnder (Get-MainElement))) {
        $n = try { $e.Current.Name } catch { '' }
        if (-not $seen) { if ($n -match $script:GamesRows[$Row]) { $seen = $true }; continue }
        if ($n -match $choice) { return $e }
    }
    $null
}

function Get-Busy { $b = Find-One (Get-MainElement) '' '' '\bbusy\b'; if ($b) { "$($b.Current.Name)".Trim() } }

# Games mode On or Off (Shut down and apply: the machine restarts), or NVIDIA updates (Save, no restart). '' when done.
function Set-Games($S, [string]$Row, [bool]$On) {
    if (-not (Open-MachinePage $S)) { return "the machine's page didn't show Games" }
    $c = Wait-For { Find-GamesChoice $Row $On } 8
    if (-not (Use-Element $c)) { return "no $Row $(if ($On) { 'On' } else { 'Off' }) to choose" }
    $button = if ($Row -eq 'games') { '^(Shut down and apply|Apagar y aplicar)$' } else { '^(Save|Guardar)$' }
    $go = Wait-For { Find-One (Get-MainElement) 'Button' $button } 5
    if (-not (Use-Element $go)) { return "no $(Get-Label $button)" }
    $null = Wait-For { Get-Busy } 20
    if (-not (Wait-For { -not (Get-Busy) } 420 1000)) { return "still busy: $(Get-Busy)" }
    $said = Find-One (Get-MainElement) '' 'Update the GPU driver|Actualiza el driver'
    if ($said) { return $said.Current.Name }
    ''
}

function Get-MachineRow($S) { @(Get-Machines | Where-Object name -eq $S.Vm) | Select-Object -First 1 }

function Test-GamesMode($S) {
    $first = Get-GamesState $S 60
    if ($first.NVSTORE -ne 'True') {
        foreach ($id in 'R80', 'R81', 'R82', 'R83', 'R84', 'R85') { NotRun $id $script:CheckIds[$id] "the machine's Windows has no NVIDIA driver files from this PC ($(Format-Probe $first))" }
        return
    }
    $applied = $false
    try {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $err = Set-Games $S 'games' $true
        $applied = -not $err
        $p = Get-GamesState $S
        $row = Get-MachineRow $S
        Pass R80 ($applied -and $row -and [string]$row.state -eq 'Running' -and $p.Count -gt 3) "in $([int]$sw.Elapsed.TotalSeconds) s; $(if ($err) { "error: $err; " })state: $(if ($row) { $row.state } else { 'gone' })"
        Pass R81 ($p.NVAPI_ORIG -eq 'True' -and $p.NGX -match 'HostDriverStore') "nvapi64_orig.dll: $($p.NVAPI_ORIG); NGXCore FullPath: '$($p.NGX)'"
        Pass R82 ($p.GL64_KEPT -eq 'True' -and $p.GL32_KEPT -eq 'True' -and $p.GL -match 'NVIDIA') "kept 64 $($p.GL64_KEPT), 32 $($p.GL32_KEPT); OpenGL renderer '$($p.GL)'"
        Pass R83 ($p.PAIRING -eq '0' -and $p.AWAKE -eq 'True') "GpuVirtualizationFlags '$($p.PAIRING)'; processors awake: $($p.AWAKE)"
        $allowed = $p.GAMES -match '"dlss":true' -and $p.GAMES -match '"nvidiaUpdates":true' -and $p.RULE -eq 'False'
        $sw.Restart()
        $err = Set-Games $S 'updates' $false
        $q = Get-GamesState $S 60
        $blocked = -not $err -and $q.RULE -eq 'True' -and $q.GAMES -match '"nvidiaUpdates":false'
        Pass R84 ($allowed -and $blocked -and $sw.Elapsed.TotalSeconds -lt 60) "updates allowed: games.json $($p.GAMES), rule $($p.RULE); updates off in $([int]$sw.Elapsed.TotalSeconds) s: $(if ($err) { "error: $err; " })games.json $($q.GAMES), rule $($q.RULE)"
    }
    finally {
        if ($applied -or (Get-GamesState $S 30).NVAPI_ORIG -eq 'True') {
            $err = Set-Games $S 'games' $false
            $p = Get-GamesState $S
            $row = Get-MachineRow $S
            $clean = $p.NVAPI_ORIG -eq 'False' -and $p.GL64_KEPT -eq 'False' -and $p.GL32_KEPT -eq 'False' -and $p.NGX -notmatch 'HostDriverStore' -and $p.PAIRING -eq '' -and $p.AWAKE -eq 'False' -and $p.RULE -eq 'False'
            Pass R85 (-not $err -and $row -and [string]$row.state -eq 'Running' -and $clean) "$(if ($err) { "error: $err; " })state: $(if ($row) { $row.state } else { 'gone' }); $(Format-Probe $p)"
        }
    }
}
