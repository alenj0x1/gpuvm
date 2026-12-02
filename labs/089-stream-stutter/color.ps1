# Lab 089: colour through the stream. Shows a full-screen window of known colour patches in the machine's session
# for a few seconds, takes this PC's screen (the viewer full screen, 1:1 with the machine's 1920x1080) and compares
# each patch's centre with the value drawn in the machine. Out: out\color-<label>.json and .png
param([Parameter(Mandatory)][string]$Name, [string]$Label = 'now', [int]$Seconds = 7)
$guest = Join-Path $PSScriptRoot 'guest.ps1'
$out = Join-Path $PSScriptRoot 'out'
$patches = @(
    @(0, 0, 0), @(16, 16, 16), @(32, 32, 32), @(64, 64, 64), @(128, 128, 128), @(192, 192, 192), @(235, 235, 235), @(255, 255, 255),
    @(255, 0, 0), @(0, 255, 0), @(0, 0, 255), @(255, 255, 0), @(0, 255, 255), @(255, 0, 255), @(224, 172, 140), @(70, 110, 200)
)
$cols = 8; $rows = 2; $w = 1920 / $cols; $h = 1080 / $rows
$list = ($patches | ForEach-Object { '@(' + ($_ -join ',') + ')' }) -join ','
$form = @"
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
`$p = @($list)
`$f = New-Object Windows.Forms.Form
`$f.FormBorderStyle = 'None'; `$f.TopMost = `$true; `$f.StartPosition = 'Manual'
`$f.Bounds = [Drawing.Rectangle]::new(0, 0, 1920, 1080); `$f.ShowInTaskbar = `$false
`$f.Add_Paint({ param(`$s, `$e) for (`$i = 0; `$i -lt `$p.Count; `$i++) { `$c = `$p[`$i]; `$b = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(`$c[0], `$c[1], `$c[2])); `$e.Graphics.FillRectangle(`$b, (`$i % $cols) * $w, [math]::Floor(`$i / $cols) * $h, $w, $h); `$b.Dispose() }
  `$sc = @([Drawing.Color]::FromArgb(255,0,0), [Drawing.Color]::FromArgb(0,0,255), [Drawing.Color]::FromArgb(255,255,255), [Drawing.Color]::FromArgb(0,160,0))
  for (`$x = 0; `$x -lt 400; `$x++) { `$pen = New-Object Drawing.Pen `$sc[`$x % 4]; `$e.Graphics.DrawLine(`$pen, 760 + `$x, 440, 760 + `$x, 639); `$pen.Dispose() } })
`$t = New-Object Windows.Forms.Timer; `$t.Interval = $($Seconds * 1000); `$t.Add_Tick({ `$f.Close() }); `$t.Start()
[void]`$f.ShowDialog()
"@
$start = @"
`$user = (Get-CimInstance Win32_ComputerSystem).UserName
New-Item -ItemType Directory -Force C:\Users\Public\lab089 | Out-Null
Set-Content C:\Users\Public\lab089\color.ps1 @'
$form
'@
`$a = New-ScheduledTaskAction -Execute powershell.exe -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\Users\Public\lab089\color.ps1'
Register-ScheduledTask -TaskName lab089color -Action `$a -Principal (New-ScheduledTaskPrincipal -UserId `$user -LogonType Interactive) -Force | Out-Null
Start-ScheduledTask -TaskName lab089color
'ok'
"@
& pwsh -File $guest -Name $Name -Script $start -TimeoutSec 60 | Out-Null
Start-Sleep -Seconds ([math]::Max(3, $Seconds - 3))
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object Drawing.Bitmap $b.Width, $b.Height
$g = [Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size); $g.Dispose()
$bmp.Save((Join-Path $out "color-$Label.png"), [Drawing.Imaging.ImageFormat]::Png)
$sx = $b.Width / 1920; $sy = $b.Height / 1080
$res = for ($i = 0; $i -lt $patches.Count; $i++) {
    $cx = [int]((($i % $cols) + 0.5) * $w * $sx); $cy = [int](([math]::Floor($i / $cols) + 0.5) * $h * $sy)
    $r = 0; $gg = 0; $bb = 0; $n = 0
    for ($dx = -10; $dx -le 10; $dx += 2) { for ($dy = -10; $dy -le 10; $dy += 2) { $px = $bmp.GetPixel($cx + $dx, $cy + $dy); $r += $px.R; $gg += $px.G; $bb += $px.B; $n++ } }
    $want = $patches[$i]
    [pscustomobject]@{ want = ($want -join ','); got = ('{0},{1},{2}' -f [math]::Round($r / $n), [math]::Round($gg / $n), [math]::Round($bb / $n)); diff = ('{0},{1},{2}' -f ([math]::Round($r / $n) - $want[0]), ([math]::Round($gg / $n) - $want[1]), ([math]::Round($bb / $n) - $want[2])) }
}
$stripes = @(@(255, 0, 0), @(0, 0, 255), @(255, 255, 255), @(0, 160, 0))
$err = 0; $n = 0
if ($sx -eq 1 -and $sy -eq 1) {
    for ($x = 770; $x -lt 1150; $x++) { for ($y = 460; $y -lt 620; $y += 8) {
        $px = $bmp.GetPixel($x, $y); $k = $stripes[($x - 760) % 4]
        $err += [math]::Abs($px.R - $k[0]) + [math]::Abs($px.G - $k[1]) + [math]::Abs($px.B - $k[2]); $n += 3 } }
    "1-px colour stripes: mean error {0:N1} of 255 per channel" -f ($err / $n)
}
$bmp.Dispose()
$res | ConvertTo-Json | Set-Content (Join-Path $out "color-$Label.json")
$res | Format-Table -AutoSize
& pwsh -File $guest -Name $Name -Script 'Unregister-ScheduledTask -TaskName lab089color -Confirm:$false -ErrorAction SilentlyContinue' -TimeoutSec 60 | Out-Null
