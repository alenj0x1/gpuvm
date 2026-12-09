# What the person does with the picture and sees over it: the viewer's shortcuts, the side panel and its widgets, the
# notch, their own mouse and keyboard while an agent works, and what the viewer says in its log.

$script:CheckIds['R44'] = 'the viewer keeps the NVIDIA GPU at full clocks while it streams'
$script:CheckIds['R45'] = 'a machine with the GPU streams in full colour (4:4:4)'
$script:CheckIds['R46'] = 'the picture takes the keyboard after a click'
$script:CheckIds['R47'] = 'Ctrl+Alt+Shift+P: the notch says the screenshot was saved, and the file is there'
$script:CheckIds['R48'] = 'Ctrl+Alt+Shift+R: the notch shows Recording, and once stopped an H.264 video is saved'
$script:CheckIds['R49'] = 'Ctrl+Alt+Shift+X switches full screen and back, the picture staying in front'
$script:CheckIds['R50'] = 'Ctrl+Alt+Shift+G opens the side panel at the picture''s right edge, and closes it with the picture in front'
$script:CheckIds['R51'] = 'Actions: full screen switches and the panel follows the picture, and back'
$script:CheckIds['R52'] = 'Ctrl+Alt+Shift+B saves the last 30 s as a clip when it is on, and says to turn it on when it is off'
$script:CheckIds['R53'] = 'Ctrl+Alt+Shift+C frees the mouse held for games'
$script:CheckIds['R54'] = 'Actions: Disconnect ends the viewer, and open_viewer brings the picture back in front'
$script:CheckIds['R55'] = 'with "Disconnect it", Ctrl+Alt+Shift+H ends the viewer within 15 s'
$script:CheckIds['R56'] = 'a machine without a GPU shows its picture, in 4:2:0 decoded by this PC''s GPU'
$script:CheckIds['R57'] = 'person input: hovering the picture never takes control, and the agent''s command runs to the end'
$script:CheckIds['R58'] = 'person input: the person''s typing reaches Notepad in the machine'
$script:CheckIds['R59'] = 'person input: a key while the agent works takes control and doesn''t reach the machine'
$script:CheckIds['R60'] = 'person input: an administrator prompt with the picture on screen shows nothing of GpuVM''s, Escape answers No, no consent.exe is left'
$script:CheckIds['R61'] = 'person input: a file dragged from Explorer onto the picture shows "Drop to send" and arrives in Desktop\Received'
$script:CheckIds['R62'] = 'Clipboard widget: what was copied on the PC is listed, and Paste puts it on the machine''s clipboard'
$script:CheckIds['R63'] = 'Capture widget: Record and Stop save a video in Videos\GpuVM\<machine>, and Show in folder opens it, and Screenshot saves a picture'
$script:CheckIds['R64'] = 'a paused machine''s picture doesn''t change, and once resumed it does'
$script:CheckIds['R65'] = 'overlays: the agent''s notch is drawn (dark, no pale box)'
$script:CheckIds['R66'] = 'overlays: only the agent''s cursor shows where it clicked (no Windows cursor behind it)'
$script:CheckIds['R67'] = 'overlays: the notch saying the person has control is drawn'
$script:CheckIds['R68'] = 'overlays: the recording notch is drawn'
$script:CheckIds['R69'] = 'overlays: opening the side panel leaves the notch where it was'
$script:CheckIds['R70'] = 'overlays: after the panel closes, the pointer reaches the notch''s Take control, and the keyboard is back on the picture'
$script:CheckIds['R75'] = 'no flash: closing the side panel'
$script:CheckIds['R77'] = 'no flash: the viewer closing'

# ---------- the viewer's log

function Get-ViewerLog([string]$Vm) {
    $s = (Get-Content (Join-Path $env:LOCALAPPDATA 'GpuVM\viewer-sandboxes.json') -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json).$Vm
    if (-not $s) { return '' }
    $f = Get-ChildItem (Join-Path $env:LOCALAPPDATA "Packages\$($s.ToLower())\AC\Viewer\logs") -Filter 'Moonlight-*.log' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $f) { return '' }
    $fs = [IO.FileStream]::new($f.FullName, 'Open', 'Read', 'ReadWrite, Delete')
    try { [IO.StreamReader]::new($fs).ReadToEnd() } finally { $fs.Dispose() }
}

# VIDEO_FORMAT_MASK_YUV444 (Limelight.h).
function Get-StreamFormat([string]$Vm) {
    $f = Wait-For { [regex]::Match((Get-ViewerLog $Vm), 'Video stream is \S+ \(format 0x([0-9a-fA-F]+)\)').Groups[1].Value } 15
    [pscustomobject]@{ Hex = $f; Bits = $(if ($f) { [Convert]::ToInt32($f, 16) } else { 0 }) }
}

function Test-ViewerLog($S) {
    $kept = Wait-For { [regex]::Match((Get-ViewerLog $S.Vm), 'GPU clocks kept up while streaming: \w+').Value } 15
    Pass R44 ($kept -match ': yes$') $(if ($kept) { $kept } else { 'no such line in the viewer''s log' })
    $f = Get-StreamFormat $S.Vm
    Pass R45 ([bool]($f.Bits -band 0xCC04)) "format 0x$($f.Hex)"
}

function Test-NoGpuPicture($S) {
    $p = Wait-For { $x = Get-ViewerPicture; if (Test-LivePicture $x) { $x } } 20 1000
    if (-not $p) { $p = Get-ViewerPicture }
    Save-Bitmap $(if ($p) { $p.Bitmap }) 'viewer-no-gpu'
    $f = Get-StreamFormat $S.Rp
    Pass R56 ((Test-LivePicture $p) -and $f.Bits -and -not ($f.Bits -band 0xCC04)) ("picture {0}; format 0x{1}" -f $(if ($p) { "dark {0:P0}, {1} colors, spread {2:N0}" -f $p.Dark, $p.Colors, $p.Spread } else { 'none' }), $f.Hex)
}

# ---------- captures

function Get-CaptureDirs([switch]$Video) {
    $dirs = [Collections.Generic.List[string]]::new()
    $dirs.Add((Join-Path ([Environment]::GetFolderPath($(if ($Video) { 'MyVideos' } else { 'MyPictures' }))) 'GpuVM'))
    $pattern = '"' + $(if ($Video) { 'videosDir' } else { 'shotsDir' }) + '":"((?:[^"\\]|\\.)+)"'
    $ldb = Join-Path $env:LOCALAPPDATA "$(Get-AppId)\EBWebView\Default\Local Storage\leveldb"
    foreach ($f in Get-ChildItem -LiteralPath $ldb -File -ErrorAction SilentlyContinue | Where-Object { $_.Extension -in '.log', '.ldb' }) {
        try { $fs = [IO.FileStream]::new($f.FullName, 'Open', 'Read', 'ReadWrite, Delete'); $ms = [IO.MemoryStream]::new(); $fs.CopyTo($ms); $fs.Dispose(); $bytes = $ms.ToArray() } catch { continue }
        $text = [Text.Encoding]::Latin1.GetString($bytes) -replace "`0", ''
        foreach ($m in [regex]::Matches($text, $pattern)) { $dirs.Add(($m.Groups[1].Value -replace '\\\\', '\')) }
    }
    @($dirs | Select-Object -Unique)
}

function Get-Shown($Dirs) { ($Dirs | ForEach-Object { $_.Replace($env:USERPROFILE, '%USERPROFILE%') }) -join '; ' }

function Get-CaptureFiles($Dirs, [string]$Vm) { @(foreach ($d in $Dirs) { Get-ChildItem -LiteralPath (Join-Path $d $Vm) -File -ErrorAction SilentlyContinue | ForEach-Object FullName }) }

function Wait-NewCapture($Dirs, [string]$Vm, $Before, [string]$Pattern, [double]$Seconds) {
    Wait-For { @(Get-CaptureFiles $Dirs $Vm | Where-Object { $Before -notcontains $_ -and $_ -match $Pattern -and (Get-Item -LiteralPath $_).Length -gt 0 }) | Select-Object -First 1 } $Seconds 500
}

# ---------- the person handing the machine back

function Get-AppStorage([string]$Pattern) {
    $dir = Join-Path $env:LOCALAPPDATA "$(Get-AppId)\EBWebView\Default\Local Storage\leveldb"
    foreach ($f in @(Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue | Where-Object Extension -in '.log', '.ldb' | Sort-Object LastWriteTime -Descending)) {
        $fs = [IO.FileStream]::new($f.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)
        try { $buf = [byte[]]::new($fs.Length); $null = $fs.Read($buf, 0, $buf.Length) } finally { $fs.Dispose() }
        $text = [Text.Encoding]::Latin1.GetString($buf) -replace "`0", ''
        $m = [regex]::Matches($text, $Pattern)
        if ($m.Count) { return $m[$m.Count - 1] }
    }
    $null
}

function Get-TakeControlPref { $m = Get-AppStorage '"takeControl":"(\w+)"'; if ($m) { $m.Groups[1].Value } else { 'input' } }

# Where the person put the notch over the picture, as fractions of it.
function Get-NotchPos {
    $m = Get-AppStorage '"notchPos":\{"x":([\d.]+),"y":([\d.]+)\}'
    if ($m) { [pscustomobject]@{ X = [double]$m.Groups[1].Value; Y = [double]$m.Groups[2].Value } } else { [pscustomobject]@{ X = 0.5; Y = 0.93 } }
}

function Test-Paused($S) { (Invoke-Tool $S.Mcp 'list_machines' @{} 30).Text -match "$([regex]::Escape($S.Vm))[^\n]*paused" }

# Ctrl+Alt+Shift+A with the agent waiting for the person (the wait starts first: a hand-back before it would answer
# that the machine isn't paused). Returns the agent's answer, or why the keys weren't sent.
function Send-HandBack($S) {
    if (-not (Test-Paused $S)) { return 'not paused' }
    $null = Focus-Picture
    $wait = Start-Tool $S.Mcp 'wait_for_person' @{ machine = $S.Vm; waitSeconds = 15 }
    $at = Get-Date -Format 'HH:mm:ss.fff'
    $sent = Send-ViewerCombo 'A'
    $back = Read-Tool $S.Mcp $wait 25
    if ($sent) { return "not sent: $sent" }
    if (Test-HandedBack $back.Text) { $back.Text } else { "$($back.Text) (keys sent at $at, paused now: $(Test-Paused $S))" }
}

# A hand-back between checks: when the machine didn't come back, what it answered goes in the run's log.
function Invoke-HandBack($S, [string]$Where) {
    $r = Send-HandBack $S
    if (-not (Test-HandedBack $r)) { Write-Real "     hand-back $Where`: $r" }
}

function Test-HandedBack([string]$Text) { $Text -match 'handed .* back|te devolvi|isn''t paused|not paused' }

# The picture's spot of a point of a screenshot $W wide and $H high (the picture keeps the machine's proportions).
function Get-PicturePoint($V, [double]$X, [double]$Y, [double]$W, [double]$H) {
    $k = [Math]::Min($V.W / $W, $V.H / $H)
    [pscustomobject]@{ X = [int]($V.X + ($V.W - $W * $k) / 2 + $X * $k); Y = [int]($V.Y + ($V.H - $H * $k) / 2 + $Y * $k) }
}

function Get-PictureSample {
    $v = Get-Viewer
    if (-not $v) { return $null }
    [RealMore]::Grab($v.X + [int]($v.W * 0.25), $v.Y + [int]($v.H * 0.25), [int]($v.W * 0.5), [int]($v.H * 0.5))
}

function Get-SampleChange($A, $B) { if ($A -and $B -and $A.Width -eq $B.Width -and $A.Height -eq $B.Height) { [RealMore]::Changed($A, $B, 0, 0, $A.Width, $A.Height) } else { -1 } }

function Get-Widget([string]$Pattern) { Get-PanelWidget $Pattern }

function Find-WidgetButton([string]$Widget, [string]$Pattern) { $w = Get-Widget $Widget; if ($w) { Find-One $w 'Button' $Pattern } }

function Close-Panel {
    $p = Get-Panel
    if (-not $p) { return $true }
    $null = Focus-Picture
    $null = Send-ViewerCombo 'G'
    [bool](Wait-For { -not (Get-Panel) } 5)
}

function Open-Panel {
    if (-not (Focus-Picture)) { return $null }
    $null = Send-ViewerCombo 'G'
    Wait-For { $p = Get-Panel; if ($p -and (Get-PanelWidget '^(Actions|Acciones)$')) { $p } } 8
}

# A copy of every format on the PC's clipboard; $null when one can't be read back.
function Save-PcClipboard {
    try {
        $src = [Windows.Forms.Clipboard]::GetDataObject()
        $formats = if ($src) { @($src.GetFormats($false)) } else { @() }
        $copy = [Windows.Forms.DataObject]::new()
        foreach ($f in $formats) {
            $d = $src.GetData($f, $false)
            if ($null -eq $d) { return $null }
            $copy.SetData($f, $false, $d)
        }
        [pscustomobject]@{ Data = $copy; Formats = $formats }
    } catch { $null }
}

# Puts the copy back; $true when the clipboard then holds every saved format, text the same (Windows adds the formats it
# converts text to, such as Text and Locale for UnicodeText).
function Restore-PcClipboard($Saved) {
    try {
        if (-not $Saved.Formats.Count) { [Windows.Forms.Clipboard]::Clear(); return -not @([Windows.Forms.Clipboard]::GetDataObject().GetFormats($false)).Count }
        [Windows.Forms.Clipboard]::SetDataObject($Saved.Data, $true, 5, 200)
        $now = [Windows.Forms.Clipboard]::GetDataObject()
        foreach ($f in $Saved.Formats) {
            if (-not $now.GetDataPresent($f, $false)) { return $false }
            $was = $Saved.Data.GetData($f, $false)
            if ($was -is [string] -and $now.GetData($f, $false) -ne $was) { return $false }
        }
        $true
    } catch { $false }
}

# ---------- the person's moment with the picture: every check that needs their real mouse and keyboard on it

$script:PictureIds = 'R16', 'R17', 'R18', 'R46', 'R47', 'R48', 'R49', 'R50', 'R51', 'R54', 'R57', 'R58', 'R59', 'R60', 'R61', 'R62', 'R63', 'R65', 'R66', 'R67', 'R68', 'R69', 'R70', 'R75', 'R77'

function Test-PersonInput($S) {
    $tag = $S.Tag
    $S | Add-Member -NotePropertyName Hidden -NotePropertyValue $false -Force
    # Set up through the agent, before the person's moment: Notepad in front in the machine for their typing.
    $home_ = Get-GuestHome $S
    Close-GuestApps $S
    # Notepad in the corner away from the notch: the notches are measured against the machine's desktop, not a white page.
    $np = Get-NotchPos
    $nx = if ($np.X -ge 0.5) { 0.03, 0.40 } else { 0.60, 0.97 }
    $ny = if ($np.Y -ge 0.5) { 0.06, 0.50 } else { 0.50, 0.92 }
    $fx = ($nx[0] + $nx[1]) / 2; $fy = ($ny[0] + $ny[1]) / 2
    $null = Invoke-Guest $S 'Start-Process notepad' 30 'Opening Notepad'
    $null = Wait-GuestWindow $S 'Notepad|Bloc de notas'
    $null = Invoke-Guest $S ([string]::Format([cultureinfo]::InvariantCulture, 'Add-Type -AssemblyName System.Windows.Forms; Add-Type -Namespace G -Name W -MemberDefinition ''[DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool r);''; $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; $h = (Get-Process notepad | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1).MainWindowHandle; [G.W]::MoveWindow($h, [int]($b.Width * {0}), [int]($b.Height * {1}), [int]($b.Width * {2}), [int]($b.Height * {3}), $true)', $nx[0], $ny[0], ($nx[1] - $nx[0]), ($ny[1] - $ny[0]))) 30
    Set-FocusPoint $fx $fy
    $clipText = "real-clip-$tag"
    $clipWas = Save-PcClipboard; $clipOk = $null -ne $clipWas
    $drop = Join-Path ([IO.Path]::GetTempPath()) "real-drop-$tag.txt"
    [IO.File]::WriteAllText($drop, "real-dropped-$tag")
    $explorer = $null; $down = $false
    if (-not (Wait-PersonQuiet 5 60)) {
        foreach ($id in $script:PictureIds) { NotRun $id $script:CheckIds[$id] 'the mouse or keyboard was in use for a minute' }
        Remove-Item -LiteralPath $drop -Force -ErrorAction SilentlyContinue
        Set-FocusPoint
        return
    }
    # The app takes input as the person's only 4 s after the picture showed (before, it is the viewer settling).
    $null = Wait-For { ((Get-Date) - $S.ShownAt).TotalSeconds -ge 6 } 10
    try {
        # The agent clicks and works: its notch, its cursor, and the person's hovering.
        $shot = Get-AgentShot $S @{ maxWidth = 640 }
        $ax = [int]($shot.W * $fx); $ay = [int]($shot.H * $fy)
        $null = Invoke-Tool $S.Mcp 'click' @{ machine = $S.Vm; x = $ax; y = $ay; intent = 'Clicking in Notepad' } 30
        $intent = 'Hover check'
        $pending = Start-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Sleep -Seconds 8'; intent = $intent }
        $n = Wait-Notch $intent 6
        $d = Measure-Drawn $n 'agent notch'
        Pass R65 ($n -and $n.Text -match $intent -and $d.Ok) "text: $($n.Text); $($d.Detail)"
        $v = Get-Viewer
        $pt = if ($v -and $shot.W) { Get-PicturePoint $v $ax $ay $shot.W $shot.H }
        $black = if ($pt) { [RealMore]::Black($pt.X - 4, $pt.Y - 4, 24, 30) } else { -1 }
        if ($pt) { $crop = [RealMore]::Grab($pt.X - 40, $pt.Y - 40, 120, 110); Save-Bitmap $crop 'agent-cursor'; $crop.Dispose() }
        $cursor = @(Get-AppWindows | Where-Object { (Get-Texts (Get-Element $_.Handle)) -match 'Real layer' }).Count
        Pass R66 ($black -ge 0 -and $black -lt 60 -and $cursor) "$black black pixels at the click (Windows' arrow is ~380); the agent's cursor window: $cursor"
        $texts = [Collections.Generic.List[string]]::new()
        $from = $null
        foreach ($spot in @(@(0.3, 0.5), @(0.62, 0.42), @(0.5, 0.72), @(0.72, 0.64), @(0.4, 0.32), @(0.55, 0.55))) {
            $v = Get-Viewer
            if (-not $v) { break }
            $to = @(($v.X + [int]($v.W * $spot[0])), ($v.Y + [int]($v.H * $spot[1])))
            if (-not $from) { $from = $to }
            for ($i = 1; $i -le 10; $i++) { [RealMore]::Move($from[0] + ($to[0] - $from[0]) * $i / 10, $from[1] + ($to[1] - $from[1]) * $i / 10); Start-Sleep -Milliseconds 30 }
            $from = $to
            Start-Sleep -Milliseconds 250
            $x = Get-Notch
            if ($x) { $texts.Add($x.Text) }
        }
        $took = @($texts | Where-Object { $_ -match $script:Control }).Count
        $reply = Read-Tool $S.Mcp $pending 20
        $paused = Test-Paused $S
        Pass R57 ($texts.Count -and -not $took -and $reply.Text -notmatch 'took control' -and -not $reply.Error -and -not $paused) "$($texts.Count) notch samples, took control in $took; the command: $($reply.Text); paused: $paused"

        # A click on the picture takes control; the picture has the keyboard; the person types in Notepad.
        $mode = Get-TakeControlPref
        $v = Get-Viewer
        if ($mode -eq 'button') {
            $b = Wait-For { $n = Get-Notch; if ($n) { $e = Find-Named $n.Root '^\W*(Take control|Tomar el control)\W*$' ([Windows.Automation.ControlType]::Button); if ($e) { [pscustomobject]@{ E = $e; W = $n.Window } } } } 5
            $pending = Start-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Sleep -Seconds 6'; intent = 'Waiting' }
            $clicked = $b -and (Click-InWindow $b.E $b.W)
        }
        else { $clicked = Click-Picture $fx $fy }
        $n = Wait-Notch $script:Control 8
        $paused = Test-Paused $S
        Pass R16 ($clicked -and $n -and $n.Text -match $script:Control -and $paused) "take control by $mode; clicked: $([bool]$clicked); notch: $($n.Text); list_machines paused: $paused"
        $d = Measure-Drawn $n 'control notch'
        Pass R67 ($n -and $n.Text -match $script:Control -and $d.Ok) $d.Detail
        if ($mode -eq 'button') { $null = Read-Tool $S.Mcp $pending 15; $null = Click-Picture $fx $fy }
        $front = [bool](Wait-For { $x = Get-Viewer; $x -and [RealWin]::GetForegroundWindow() -eq $x.Handle } 3)
        $inside = if ($x = Get-Viewer) { [RealMore]::KeyboardIn($x.Handle) } else { 'no viewer' }
        Pass R46 ($front -and $inside -eq 'itself') "in front: $([RealWin]::Foreground()); keyboard inside the viewer: $inside"
        if ($front) { [RealMore]::Type("real-human-$tag") }

        # The viewer's shortcuts.
        $shots = Get-CaptureDirs
        $before = Get-CaptureFiles $shots $S.Vm
        $sent = Send-ViewerCombo 'P'
        $n = Wait-Notch 'Screenshot saved|Captura guardada' 10
        $file = Wait-NewCapture $shots $S.Vm $before '\.(png|jpe?g|bmp|webp)$' 15
        Pass R47 (-not $sent -and $n -and $n.Text -match 'Screenshot saved|Captura guardada' -and $file) "$(if ($sent) { "not sent: $sent; " })notch: $($n.Text); file: $(if ($file) { Split-Path $file -Leaf } else { "none in $(Get-Shown $shots)" })"

        $videos = Get-CaptureDirs -Video
        $before = Get-CaptureFiles $videos $S.Vm
        $null = Focus-Picture
        $sent = Send-ViewerCombo 'R'
        $n = Wait-Notch 'Recording|Grabando' 10
        # The agent's own recording of its work is stopped by the first press: the second starts the person's.
        if ($n -and $n.Text -match 'Recording saved|Grabaci.n guardada') { Start-Sleep -Seconds 2; $before = Get-CaptureFiles $videos $S.Vm; $sent = Send-ViewerCombo 'R'; $n = Wait-Notch '(Recording|Grabando)(?!\s*(saved|guardad))' 10 }
        $recording = $n -and $n.Text -match '(Recording|Grabando)(?!\s*(saved|guardad))'
        $d = Measure-Drawn $n 'recording notch'
        Pass R68 ($recording -and $d.Ok) "notch: $($n.Text); $($d.Detail)"
        Start-Sleep -Seconds 3
        $null = Focus-Picture
        $sent2 = Send-ViewerCombo 'R'
        $file = Wait-NewCapture $videos $S.Vm $before '\.(mp4|mkv|mov)$' 30
        $entry = if ($file) { [regex]::Match([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file)), 'avc1|hvc1|hev1|av01').Value }
        Pass R48 (-not $sent -and -not $sent2 -and $recording -and $entry -eq 'avc1') "$(if ($sent -or $sent2) { "not sent: $sent $sent2; " })recording: $recording; video: $(if ($file) { "$(Split-Path $file -Leaf), sample entry $entry" } else { "none in $(Get-Shown $videos)" })"

        $startFull = Test-FullScreen (Get-Viewer)
        $null = Focus-Picture
        $sent = Send-ViewerCombo 'X'
        $flipped = Wait-For { (Test-FullScreen (Get-Viewer)) -ne $startFull } 8
        Start-Sleep -Milliseconds 800
        $inFront = Test-PictureOnScreen
        $null = Focus-Picture
        $sent2 = Send-ViewerCombo 'X'
        $back = Wait-For { (Test-FullScreen (Get-Viewer)) -eq $startFull } 8
        Start-Sleep -Milliseconds 800
        Pass R49 (-not $sent -and -not $sent2 -and $flipped -and $back -and $inFront -and (Test-PictureOnScreen)) "full screen at first: $startFull; switched: $([bool]$flipped), in front: $inFront; switched back: $([bool]$back)"

        # The last 30 s (turned on before the picture opened, so the viewer holds them by now): the notch says so once
        # the clip is written, which takes a while.
        $before = Get-CaptureFiles $videos $S.Vm
        $null = Focus-Picture
        $sent = Send-ViewerCombo 'B'
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $n = $null; $clip = $null
        while ($sw.Elapsed.TotalSeconds -lt 40 -and -not $n) {
            $x = Get-Notch
            if ($x -and $x.Text -match 'Clip saved|Clip guardado') { $n = $x }
            if (-not $clip) { $clip = Get-CaptureFiles $videos $S.Vm | Where-Object { $before -notcontains $_ -and $_ -match '\.(mp4|mkv|mov)$' } | Select-Object -First 1 }
            Start-Sleep -Milliseconds 250
        }
        if (-not $clip) { $clip = Wait-NewCapture $videos $S.Vm $before '\.(mp4|mkv|mov)$' 10 }
        $S | Add-Member -NotePropertyName ClipOn -NotePropertyValue "$(if ($sent) { "not sent: $sent; " })on: notch $(if ($n) { "$($n.Text) after $([int]$sw.Elapsed.TotalSeconds) s" } else { "$((Get-Notch).Text) for 40 s" }), clip $(if ($clip) { Split-Path $clip -Leaf } else { 'none' })" -Force
        $S | Add-Member -NotePropertyName ClipOnOk -NotePropertyValue ([bool](-not $sent -and $n -and $clip)) -Force

        # The side panel, against the notch with its rows settled (a notice that comes and goes changes its height).
        $notch = Wait-For { $x = Get-Notch; if ($x -and $x.Text -notmatch 'Clip saved|Clip guardado|Screenshot saved|Captura guardada|Recording saved|Grabaci.n guardada') { $x } } 5
        $panel = Open-Panel
        Start-Sleep -Milliseconds 800
        $panel = Get-Panel; $v = Get-Viewer; $after = Get-Notch
        $edge = $panel -and $v -and [Math]::Abs(($panel.X + $panel.W) - ($v.X + $v.W)) -le 4
        Pass R69 ($notch -and $after -and [Math]::Abs($after.X - $notch.X) -le 2 -and [Math]::Abs($after.Y - $notch.Y) -le 2) "notch before $($notch.X),$($notch.Y); with the panel $($after.X),$($after.Y)"

        $fs = Find-WidgetButton '^(Actions|Acciones)$' '^(Full screen|Pantalla completa|Inside GpuVM|Dentro de GpuVM)$'
        $full0 = Test-FullScreen (Get-Viewer)
        $switched = $fs -and (Use-Element $fs) -and (Wait-For { (Test-FullScreen (Get-Viewer)) -ne $full0 } 8)
        Start-Sleep -Milliseconds 1000
        $p = Get-Panel; $x = Get-Viewer
        $follows = $p -and $x -and [Math]::Abs(($p.X + $p.W) - ($x.X + $x.W)) -le 4 -and $p.H -ge $x.H - 4
        $where = if ($p -and $x) { "panel $($p.X),$($p.Y) $($p.W)x$($p.H); picture $($x.X),$($x.Y) $($x.W)x$($x.H)" } else { 'window missing' }
        $fs = Find-WidgetButton '^(Actions|Acciones)$' '^(Full screen|Pantalla completa|Inside GpuVM|Dentro de GpuVM)$'
        $restored = $fs -and (Use-Element $fs) -and (Wait-For { (Test-FullScreen (Get-Viewer)) -eq $full0 } 8)
        Start-Sleep -Milliseconds 800
        Pass R51 ($switched -and $follows -and $restored) "switched: $([bool]$switched); $where; back: $([bool]$restored)"

        if ($clipOk) {
            Set-Clipboard -Value $clipText
            $listed = Wait-For { $w = Get-Widget '^(Clipboard|Portapapeles)$'; if ($w -and (Get-Texts $w) -match [regex]::Escape($clipText)) { $w } } 8
            $paste = if ($listed) { Find-All $listed 'Button' '^(Paste in|Pegar en) ' | Select-Object -First 1 }
            if ($paste) { Show-Element $paste }
            $pasted = Use-Element $paste
        }
        $cap = Get-Widget '^(Capture|Captura)$'
        if ($cap) { Show-Element $cap }
        $stop = Find-WidgetButton '^(Capture|Captura)$' '^(Stop|Detener)\b'
        if ($stop -and (Use-Element $stop)) { $null = Wait-Notch 'Recording saved|Grabaci.n guardada' 20 }
        $before = Get-CaptureFiles $videos $S.Vm
        $rec = Wait-For { Find-WidgetButton '^(Capture|Captura)$' '^(Record|Grabar)$' } 6
        $n1 = if (Use-Element $rec) { Wait-Notch '(Recording|Grabando)(?!\s*(saved|guardad))' 10 }
        Start-Sleep -Seconds 3
        $stop = Wait-For { Find-WidgetButton '^(Capture|Captura)$' '^(Stop|Detener)\b' } 4
        $n2 = if (Use-Element $stop) { Wait-Notch 'Recording saved|Grabaci.n guardada' 20 }
        $file = Wait-NewCapture $videos $S.Vm $before '\.(mp4|mkv|mov)$' 30
        $reveal = Wait-For { Find-WidgetButton '^(Capture|Captura)$' '^(Show in folder|Mostrar en la carpeta)$' } 6
        $was = @(Get-Explorers | ForEach-Object Handle)
        $opened = (Use-Element $reveal) -and ($explorer = Wait-For { Get-Explorers | Where-Object { $was -notcontains $_.Handle } | Select-Object -First 1 } 12)
        Close-Explorer $explorer
        $before = Get-CaptureFiles $shots $S.Vm
        $shot = Wait-For { Find-WidgetButton '^(Capture|Captura)$' '^(Screenshot|Capturar)$' } 4
        $n3 = if (Use-Element $shot) { Wait-Notch 'Screenshot saved|Captura guardada' 10 }
        $image = Wait-NewCapture $shots $S.Vm $before '\.(png|jpe?g|bmp|webp)$' 15
        Pass R63 ($n1 -and $n2 -and $file -and $opened -and $explorer.Name -match [regex]::Escape($S.Vm) -and $n3 -and $image) "Record: $($n1.Text); Stop: $($n2.Text); video: $(if ($file) { Split-Path $file -Leaf } else { 'none' }); Show in folder: $(if ($explorer) { $explorer.Name } else { 'no new Explorer window' }); Screenshot: $($n3.Text), $(if ($image) { Split-Path $image -Leaf } else { 'no image' })"
        $explorer = $null

        # Filmed where the panel is: the machine's own desktop beside it redraws by itself (an icon blanks for a frame).
        $area = Get-Panel; if (-not $area) { $area = $panel }
        $closing = Measure-Flash 'closing the side panel' { $null = Focus-Picture; Send-ViewerCombo 'G' } 2500 -PictureChanges -Area $area
        $closed = Wait-For { -not (Get-Panel) } 4
        Pass R75 $closing.Ok $closing.Detail
        $pictureFront = Wait-For { Test-PictureOnScreen } 3
        Pass R50 ($panel -and $edge -and $closed -and $pictureFront) "panel: $(if ($panel) { "$($panel.X),$($panel.Y) $($panel.W)x$($panel.H)" } else { 'none' }); at the picture's right edge: $([bool]$edge); closed: $([bool]$closed); picture in front after: $([bool]$pictureFront)"

        $back = Send-HandBack $S
        Pass R17 ((Test-HandedBack $back) -and -not (Test-Paused $S)) "wait_for_person: $back"

        # After the panel closed, the notch's Take control is still reachable.
        $pending = Start-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Sleep -Seconds 10'; intent = 'Checking the button' }
        $take = Wait-For { $n = Wait-Notch 'Checking the button' 1; if ($n) { $e = Find-Named $n.Root '^\W*(Take control|Tomar el control)\W*$' ([Windows.Automation.ControlType]::Button); if ($e) { [pscustomobject]@{ E = $e; W = $n.Window } } } } 7
        $r = if ($take) { $take.E.Current.BoundingRectangle }
        $clicked = $take -and (Click-InWindow $take.E $take.W)
        $pos = [RealMore]::Cursor()
        $onButton = $r -and $pos[0] -ge $r.X -and $pos[0] -le $r.X + $r.Width -and $pos[1] -ge $r.Y -and $pos[1] -le $r.Y + $r.Height
        $n = Wait-Notch $script:Control 6
        $kb = Wait-For { $x = Get-Viewer; $x -and [RealWin]::GetForegroundWindow() -eq $x.Handle } 3
        Pass R70 ($clicked -and $onButton -and $n.Text -match $script:Control -and $kb) "pointer at $($pos -join ','), button $r; notch: $($n.Text); in front: $([RealWin]::Foreground())"
        $null = Read-Tool $S.Mcp $pending 15
        $handed = Send-HandBack $S

        # A key while the agent works takes control and stays out of the machine.
        $pausedBefore = Test-Paused $S
        $pending = Start-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Sleep -Seconds 6'; intent = 'Working in Notepad' }
        $working = [bool](Wait-Notch 'Working in Notepad' 5)
        $front = [bool]($x = Get-Viewer) -and [RealWin]::GetForegroundWindow() -eq $x.Handle
        if ($front) { [RealMore]::Type('q') }
        $n = Wait-Notch $script:Control 8
        $reply = Read-Tool $S.Mcp $pending 15
        $took = $front -and $n -and $n.Text -match $script:Control
        $handedAfter = Send-HandBack $S

        # An administrator prompt while the person sees the picture: theirs to answer in it.
        $a = Get-PictureSample
        $run = Invoke-Tool $S.Mcp 'run' @{ machine = $S.Vm; command = 'Start-Process cmd -Verb RunAs'; background = $true; intent = 'Asking for administrator rights' } 30
        $prompted = Wait-For { Get-AdminPromptCount $S } 30 1000
        $card = Wait-For { Find-AdminCard } 4
        $changed = Wait-For { $b = Get-PictureSample; $c = Get-SampleChange $a $b; if ($b) { Save-Bitmap $b 'admin-prompt-in-picture'; $b.Dispose() }; if ($c -ge 0.2) { $c } } 10
        $clicked = Click-Picture 0.08 0.5
        Start-Sleep -Milliseconds 600
        if (Get-AdminPromptCount $S) { $null = Click-Picture 0.08 0.5; Start-Sleep -Milliseconds 400 }
        $kb = [RealWin]::Foreground()
        [RealMore]::Press(0x1B)
        $gone = Wait-For { -not (Get-AdminPromptCount $S) } 10 1000
        if (-not $gone -and ($b = Get-PictureSample)) { Save-Bitmap $b 'admin-prompt-after-escape'; $b.Dispose() }
        Invoke-HandBack $S 'after Escape on the prompt (R60)'
        $consent = Wait-For { $t = (Invoke-Guest $S '"CONSENT=" + @(Get-Process consent -ErrorAction SilentlyContinue).Count' 60).Text; if ((Get-Line $t 'CONSENT') -eq '0') { $t } } 15 1000
        Pass R60 ($prompted -and -not $card -and $changed -and $clicked -and $gone -and $consent) ("{6}listed: {0}; GpuVM's card while the picture shows: {1}; picture changed: {2}; keyboard with {3}; answered by Escape: {4}; no consent.exe: {5}" -f [bool]$prompted, [bool]$card, $(if ($changed) { '{0:P0}' -f $changed } else { 'no' }), $kb, [bool]$gone, [bool]$consent, $(if (-not $prompted) { "hand-back before: $handedAfter; the agent's run: $($run.Text); " }))
        if ($a) { $a.Dispose() }

        # A file dragged from Explorer onto the picture.
        $was = @(Get-Explorers | ForEach-Object Handle)
        # Another program's window over the picture would take the drop: the picture goes in front first, Explorer beside it.
        if ($pv = Get-Viewer) { $null = [RealWin]::Front([IntPtr]$pv.Handle) }
        Start-Process explorer.exe "/select,`"$drop`""
        $explorer = Wait-For { Get-Explorers | Where-Object { $was -notcontains $_.Handle } | Select-Object -First 1 } 12
        $zone = $null; $over = $false; $got = $null; $why = ''
        if ($explorer) {
            $sb = [Windows.Forms.Screen]::FromHandle((Get-Viewer).Handle).WorkingArea
            $null = [RealMore]::MoveWindow([IntPtr]$explorer.Handle, $sb.X + 20, $sb.Y + 120, [Math]::Min(560, [int]($sb.Width / 2) - 120), [Math]::Min(520, $sb.Height - 200), $true)
            $null = [RealWin]::Front([IntPtr]$explorer.Handle)
            Start-Sleep -Seconds 1
            $item = Wait-For { Find-Named $explorer.Element "^$([regex]::Escape("real-drop-$tag"))(\.txt)?$" ([Windows.Automation.ControlType]::ListItem) } 8
            if ($item) { Show-Element $item }
            $ir = if ($item) { $item.Current.BoundingRectangle }
            $v = Get-Viewer
            $sx = if ($ir) { [int]($ir.X + [Math]::Min(40, $ir.Width / 4)) } else { 0 }; $sy = if ($ir) { [int]($ir.Y + $ir.Height / 2) } else { 0 }
            $tx = if ($v) { $v.X + [int]($v.W * 0.75) } else { 0 }; $ty = if ($v) { $v.Y + [int]($v.H * 0.55) } else { 0 }
            if ($ir -and $v -and [RealWin]::RootAt($sx, $sy) -eq [IntPtr]$explorer.Handle -and [RealWin]::RootAt($tx, $ty) -eq $v.Handle) {
                [RealMore]::Move($sx, $sy); Start-Sleep -Milliseconds 150
                [RealMore]::Down(); $down = $true; Start-Sleep -Milliseconds 150
                for ($i = 1; $i -le 30; $i++) { [RealMore]::Move($sx + ($tx - $sx) * $i / 30, $sy + ($ty - $sy) * $i / 30); Start-Sleep -Milliseconds 25 }
                $deadline = (Get-Date).AddSeconds(5); $k = 0
                while (-not $zone -and (Get-Date) -lt $deadline) { $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60; $zone = Find-Dock 'Drop to send|Soltar para enviar' }
                # The drop area shows before Windows' drag loop has seen it: only a move over it hands it the drag, as a hand does.
                $over = $false; $deadline = (Get-Date).AddSeconds(3)
                while ($zone -and -not $over -and (Get-Date) -lt $deadline) {
                    $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60
                    $over = [bool]$zone.Root.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ClassNameProperty), 'drop-veil over'))
                }
                if ($zone -and -not $over) { for ($i = 0; $i -lt 8; $i++) { $k++; [RealMore]::Move($tx + ($k % 2) * 4, $ty + ($k % 3)); Start-Sleep -Milliseconds 60 } }
                [RealMore]::Up(); $down = $false
                $got = Wait-For { $t = Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\Received\real-drop-$tag.txt" } 30; if ((Get-FileBody $t.Text) -match "real-dropped-$tag") { $t.Text } } 40 1000
            }
            else { $why = "at the file: $([RealWin]::Describe([RealWin]::RootAt($sx, $sy))); at the picture: $([RealWin]::Describe([RealWin]::RootAt($tx, $ty)))" }
        }
        else { $why = 'Explorer didn''t open on the file' }
        Pass R61 ($zone -and $got) "$why$(if (-not $why) { "Drop to send: $([bool]$zone) (taking the drag: $over); in the machine: $got" })"
        Close-Explorer $explorer; $explorer = $null
        Invoke-HandBack $S 'after the drop (R61)'

        # The agent saves the note: the person's typing is there, the key pressed while it worked isn't.
        $shot = Get-AgentShot $S @{ maxWidth = 640 }
        $null = Invoke-Tool $S.Mcp 'click' @{ machine = $S.Vm; x = [int]($shot.W * $fx); y = [int]($shot.H * $fy); intent = 'Back to Notepad' } 30
        $keys = Get-GuestKeys $S
        $file = "$home_\Desktop\real-human-$tag.txt"
        $null = Invoke-Tool $S.Mcp 'act' @{ machine = $S.Vm; intent = 'Saving the note'; actions = @(@{ type = 'key'; keys = $keys.Save }, @{ type = 'wait'; ms = 2000 }, @{ type = 'type'; text = $file }, @{ type = 'key'; keys = 'enter' }, @{ type = 'wait'; ms = 1500 }) } 60
        Complete-SaveDialog $S $file
        $saved = Get-FileBody (Invoke-Tool $S.Mcp 'read_file' @{ machine = $S.Vm; path = "Desktop\real-human-$tag.txt" } 60).Text
        Pass R58 ($saved -match "real.human.$tag") "Notepad's text: '$saved'"
        Pass R59 ($took -and $reply.Text -match 'took control|tomaste' -and $saved -match "real.human.$tag" -and $saved -notmatch 'q') "before the key: hand-back $handed, paused $pausedBefore, the agent's notch $working; picture had the keyboard: $front; notch: $($n.Text); the agent's command: $($reply.Text); Notepad's text: '$saved'"
        if ($clipOk) {
            $on = Wait-For { $t = (Invoke-Guest $S 'Get-Clipboard -Raw' 30).Text; if ($t -match [regex]::Escape($clipText)) { $t } } 15 1000
            Pass R62 ($listed -and $pasted -and $on) "listed: $([bool]$listed); Paste: $(if ($paste) { $paste.Current.Name } else { 'no button' }); on the machine's clipboard: $([bool]$on)"
        }
        else { NotRun R62 $script:CheckIds['R62'] 'something on the PC''s clipboard can''t be read back, so it couldn''t be put back as it was' }
        Close-GuestApps $S

        # The viewer's log of the person's moment goes with its sandbox: kept before the viewer ends.
        Set-Content -LiteralPath (Join-Path $S.Out 'viewer-person-input.log') -Value (Get-ViewerLog $S.Vm)

        # Disconnect from the panel's Actions, then the agent opens the picture again.
        $panel = Open-Panel
        $quit = Find-WidgetButton '^(Actions|Acciones)$' '^(Disconnect|Desconectar)$'
        # Invoking a button scrolls the panel to it: scrolled there first, so the measure sees the viewer close, not the panel move.
        if ($quit) { Show-Element $quit }
        $closing = Measure-Flash 'the viewer closing' { Use-Element $quit } 4000
        $ended = Wait-For { -not (Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Where-Object { (Get-CimInstance Win32_Process -Filter "ProcessId = $($_.Id)").CommandLine -match [regex]::Escape($S.Vm) }) } 15
        Pass R77 $closing.Ok $closing.Detail
        $o = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 120 } 140
        $shown = Wait-For { Test-PictureOnScreen } 15
        if ($shown) { $S.ShownAt = Get-Date }
        Pass R54 ($quit -and $closing.Result -and $ended -and $o.Text -match 'now sees|already shows' -and $shown) "Disconnect: $([bool]$quit); viewer ended: $([bool]$ended); open_viewer: $($o.Text); picture in front: $(if ($shown) { $true } else { "False, $(Get-PictureCover)" })"

        $null = Wait-For { ((Get-Date) - $S.ShownAt).TotalSeconds -ge 6 } 10
        $null = Focus-Picture
        Invoke-HandBack $S 'before hiding the picture (R18)'
        $sent = Send-ViewerCombo 'H'
        $hidden = Wait-For { -not (Test-PictureOnScreen) } 8
        $S.Hidden = [bool]$hidden
        Pass R18 (-not $sent -and $hidden) "$(if ($sent) { "not sent: $sent; " })picture on screen: $(Test-PictureOnScreen)"
    }
    finally {
        if ($down) { [RealMore]::Up() }
        Close-Explorer $explorer
        if (Get-Panel) { $null = Close-Panel }
        if ($clipOk -and -not (Restore-PcClipboard $clipWas)) { Write-Real "     the PC's clipboard couldn't be put back as it was ($($clipWas.Formats -join ', '))" }
        Remove-Item -LiteralPath $drop -Force -ErrorAction SilentlyContinue
        if (Test-Paused $S) { Invoke-HandBack $S 'at the end of the picture moment' }
        Set-FocusPoint
    }
}

# A paused machine stops its picture: something that changes all the time (a clock printing in a console) stands still.
function Test-PausedPicture($S) {
    $null = Invoke-Guest $S 'Start-Process powershell -ArgumentList ''-NoExit'', ''-Command'', ''while (1) { [Console]::WriteLine((Get-Date).ToString("HH:mm:ss.fff") * 6); Start-Sleep -Milliseconds 80 }'' -WindowStyle Maximized' 30 'Showing a clock'
    try {
        $console = [bool](Wait-GuestWindow $S 'PowerShell|powershell' 20)
        if (-not (Test-PictureOnScreen)) { $null = Invoke-Tool $S.Mcp 'open_viewer' @{ machine = $S.Vm; waitSeconds = 60 } 80 }
        $cover = if (-not (Wait-For { Test-PictureOnScreen } 10)) { "; picture not on screen: $(Get-PictureCover)" }
        $grab = { $v = Get-Viewer; if ($v) { [RealWin]::Capture($v.Handle) } }
        $moving = Wait-For { $c = Get-SampleChange (& $grab) ($(Start-Sleep -Milliseconds 800; & $grab)); if ($c -gt 0.002) { $c } } 10 200
        if (-not $moving) { $moving = 0 }
        $err = try { $null = Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $S.Vm; Action = 'Pause' }; '' } catch { $_.Exception.Message }
        Start-Sleep -Seconds 2
        $a = & $grab; Start-Sleep -Seconds 2; $b = & $grab
        $still = Get-SampleChange $a $b
        Save-Bitmap $b 'paused-picture'
        $err2 = try { $null = Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $S.Vm; Action = 'Resume' }; '' } catch { $_.Exception.Message }
        $again = Wait-For { $c = Get-SampleChange (& $grab) ($(Start-Sleep -Milliseconds 800; & $grab)); if ($c -gt 0.002) { $c } } 15 500
        if (-not $again) {
            # Still after Resume: the machine's own screenshots tell a stalled picture from a machine that stopped moving.
            Save-Bitmap (& $grab) 'resumed-picture'
            $x = Get-AgentShot $S; Start-Sleep -Milliseconds 800; $y = Get-AgentShot $S
            $cover += "; the machine's own screenshots changed $('{0:P2}' -f (Get-SampleChange $x.Bitmap $y.Bitmap)); state $((Get-Machines | Where-Object name -eq $S.Vm).state)"
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $late = Wait-For { $c = Get-SampleChange (& $grab) ($(Start-Sleep -Milliseconds 800; & $grab)); if ($c -gt 0.002) { $c } } 30 500
            $cover += "; the picture $(if ($late) { "moved again $([int]$sw.Elapsed.TotalSeconds + 15) s after Resume" } else { 'was still 45 s after Resume' })"
            Set-Content -LiteralPath (Join-Path $S.Out 'viewer-paused-picture.log') -Value (Get-ViewerLog $S.Vm)
        }
        Pass R64 (-not $err -and -not $err2 -and $moving -gt 0.002 -and $still -ge 0 -and $still -le 0.0005 -and $again) ("console in the machine: {4}; moving before: {0:P2}; paused: {1:P2}; resumed: {2}{3}{5}" -f $moving, $still, $(if ($again) { '{0:P2}' -f $again } else { 'still' }), $(if ($err -or $err2) { "; $err $err2" }), $console, $cover)
    }
    finally {
        if (@(Get-Machines | Where-Object { $_.name -eq $S.Vm -and [string]$_.state -eq 'Paused' }).Count) { try { $null = Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $S.Vm; Action = 'Resume' } } catch { } }
        $null = Invoke-Guest $S 'Get-Process powershell | Where-Object MainWindowTitle | Stop-Process -Force -ErrorAction SilentlyContinue' 30
    }
}
