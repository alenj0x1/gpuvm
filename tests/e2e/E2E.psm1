# 7.3: native programs get their arguments as written (the JSON's quotes reach gpuvm.com intact).
#Requires -Version 7.3
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes, WindowsBase

Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public static class E2E {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("gdi32.dll")] static extern uint GetPixel(IntPtr dc, int x, int y);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }

  // A person's click: the pointer arrives first (moves over the window), then presses.
  public static void Click(int x, int y) { SetCursorPos(x - 40, y - 30); System.Threading.Thread.Sleep(80); for (int i = 1; i <= 8; i++) { SetCursorPos(x - 40 + 5 * i, y - 30 + (30 * i) / 8); System.Threading.Thread.Sleep(15); } System.Threading.Thread.Sleep(150); mouse_event(2,0,0,0,IntPtr.Zero); System.Threading.Thread.Sleep(40); mouse_event(4,0,0,0,IntPtr.Zero); }
  public static void Move(int x, int y) { SetCursorPos(x, y); }
  // The viewer (SDL) reads scan codes.
  static void Key(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(30); }
  public static void Combo(byte key) { byte[] mods = {0x11, 0x12, 0x10}; foreach (var m in mods) Key(m, false); Key(key, false); Key(key, true); for (int i = 2; i >= 0; i--) Key(mods[i], true); }

  public static string Describe(IntPtr h) { uint pid; GetWindowThreadProcessId(h, out pid); var c = new StringBuilder(128); GetClassName(h, c, 128); string name = "?"; try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {} return name + "/" + c; }
  public static string ProcessNameAt(int x, int y) { var p = new POINT { X = x, Y = y }; IntPtr h = GetAncestor(WindowFromPoint(p), 2); uint pid; GetWindowThreadProcessId(h, out pid); try { return System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { return "?"; } }
  public static IntPtr RootAt(int x, int y) { var p = new POINT { X = x, Y = y }; return GetAncestor(WindowFromPoint(p), 2); }
  public static string At(int x, int y) { var p = new POINT { X = x, Y = y }; return Describe(WindowFromPoint(p)); }
  public static string Foreground() { return Describe(GetForegroundWindow()); }
  public static int[] Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  // Owned windows (the notch, the docks) don't show in UI Automation's list of the desktop's children.
  public static IntPtr[] WindowsOf(uint pid) { var list = new List<IntPtr>(); EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero); return list.ToArray(); }
  // Windows draws a caption on GpuVM's small windows as a white "GpuVM" title bar.
  public static int Captioned(uint pid) { int n = 0; foreach (var h in WindowsOf(pid)) { var r = Rect(h); long style = (long)GetWindowLongPtr(h, -16); if (r[2] < 900 && r[2] > 20 && r[0] > -20000 && r[1] > -20000 && (style & 0xC00000) == 0xC00000) n++; } return n; }
  // GpuVM's overlays and cards are transparent (WS_EX_NOREDIRECTIONBITMAP); its main window isn't.
  public static bool Transparent(IntPtr h) { return ((long)GetWindowLongPtr(h, -20) & 0x200000) != 0; }
  public static int[] Pixel(int x, int y) { IntPtr dc = GetDC(IntPtr.Zero); uint p = GetPixel(dc, x, y); ReleaseDC(IntPtr.Zero, dc); return new[] { (int)(p & 0xFF), (int)((p >> 8) & 0xFF), (int)((p >> 16) & 0xFF) }; }
  // What Windows 10 shows where a transparent window should be see-through.
  public static bool Pale(int x, int y) { var c = Pixel(x, y); int mx = Math.Max(c[0], Math.Max(c[1], c[2])), mn = Math.Min(c[0], Math.Min(c[1], c[2])); return c[0] + c[1] + c[2] > 540 && mx - mn < 45; }
  // BGRA bytes: share of dark and of light pixels.
  public static double[] Tones(byte[] p) { int dark = 0, light = 0, n = 0; for (int i = 0; i + 3 < p.Length; i += 8) { int s = p[i] + p[i+1] + p[i+2]; if (s < 200) dark++; if (s > 600) light++; n++; } return new[] { (double)dark / n, (double)light / n }; }
  // Short-lived patches: 4x4 blocks (of a BGRA frame `stride` bytes wide) where nearly every pixel is pale (or black)
  // now but wasn't just before nor two frames later. A bar or a box fills blocks; thin animated lines don't.
  public static int Flash(byte[] before, byte[] now, byte[] after, int stride) { return Blocks(before, now, after, stride, false); }
  public static int FlashBlack(byte[] before, byte[] now, byte[] after, int stride) { return Blocks(before, now, after, stride, true); }
  static int Blocks(byte[] b, byte[] n, byte[] a, int stride, bool black) {
    int w = stride / 4, h = n.Length / stride, count = 0;
    for (int by = 0; by + 4 <= h; by += 4) for (int bx = 0; bx + 4 <= w; bx += 4) {
      int hit = 0;
      for (int y = by; y < by + 4; y++) for (int x = bx; x < bx + 4; x++) {
        int i = y * stride + x * 4;
        bool now = black ? K(n, i) : W(n, i);
        if (now && !(black ? K(b, i) : W(b, i)) && !(black ? K(a, i) : W(a, i))) hit++;
      }
      if (hit >= 14) count++;
    }
    return count;
  }
  static bool K(byte[] p, int i) { return p[i] + p[i+1] + p[i+2] < 45; }
  // Pale, including a half-transparent light bar over a blue picture (192, 206, 220).
  static bool P(byte[] p, int i) { int b = p[i], g = p[i+1], r = p[i+2]; int mx = Math.Max(r, Math.Max(g, b)), mn = Math.Min(r, Math.Min(g, b)); return r + g + b > 540 && mx - mn < 45; }
  // Blocks with any pale pixel, grown by one block: what was already light at the start or the end, give or take the
  // pixel or two the picture is still moving by as an animation settles.
  public static bool[] PaleMask(byte[] f, int stride) {
    int w = stride / 4, h = f.Length / stride, bw = w / 4, bh = h / 4;
    var m = new bool[bw * bh];
    for (int by = 0; by < bh; by++) for (int bx = 0; bx < bw; bx++) {
      bool any = false;
      for (int y = by * 4; y < by * 4 + 4 && !any; y++) for (int x = bx * 4; x < bx * 4 + 4; x++) if (P(f, y * stride + x * 4)) { any = true; break; }
      if (!any) continue;
      for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) { int nx = bx + dx, ny = by + dy; if (nx >= 0 && ny >= 0 && nx < bw && ny < bh) m[ny * bw + nx] = true; }
    }
    return m;
  }
  // Patches that stay put for three frames (a bar left on screen) where neither the first nor the last frame was light;
  // what moves (the picture scaling as the side panel opens or closes) doesn't count.
  public static int Lasting(bool[] first, byte[] a, byte[] b, byte[] c, bool[] last, int stride) {
    int w = stride / 4, h = a.Length / stride, bw = w / 4, count = 0;
    for (int by = 0; by + 4 <= h; by += 4) for (int bx = 0; bx + 4 <= w; bx += 4) {
      int k = (by / 4) * bw + bx / 4;
      if (first[k] || last[k]) continue;
      int hit = 0;
      for (int y = by; y < by + 4; y++) for (int x = bx; x < bx + 4; x++) {
        int i = y * stride + x * 4;
        bool still = Math.Abs(a[i] - c[i]) + Math.Abs(a[i+1] - c[i+1]) + Math.Abs(a[i+2] - c[i+2]) < 18;
        if (P(a, i) && P(b, i) && P(c, i) && still) hit++;
      }
      if (hit >= 14) count++;
    }
    return count;
  }
  // White, or the pale grey of a semi-transparent white over the picture (low chroma, bright).
  static bool W(byte[] p, int i) { int b = p[i], g = p[i+1], r = p[i+2]; int mx = Math.Max(r, Math.Max(g, b)), mn = Math.Min(r, Math.Min(g, b)); return r + g + b > 600 && mx - mn < 24; }
  // Near-black pixels in a box: Windows' arrow cursor has a black edge; the agent's cursor (green, white edge) and the
  // blue wallpaper have none.
  public static int Black(int x, int y, int w, int h) { IntPtr dc = GetDC(IntPtr.Zero); int n = 0; for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) { uint p = GetPixel(dc, x + i, y + j); if ((p & 0xFF) + ((p >> 8) & 0xFF) + ((p >> 16) & 0xFF) < 90) n++; } ReleaseDC(IntPtr.Zero, dc); return n; }
  public static int White(int x, int y, int w, int h) { IntPtr dc = GetDC(IntPtr.Zero); int n = 0; for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) { uint p = GetPixel(dc, x + i, y + j); if ((p & 0xFF) > 245 && ((p >> 8) & 0xFF) > 245 && ((p >> 16) & 0xFF) > 245) n++; } ReleaseDC(IntPtr.Zero, dc); return n; }
}
'@

$script:Results = [System.Collections.Generic.List[object]]::new()
$script:Out = $null

function Start-E2ERun([string]$Out) {
    $script:Out = $Out
    New-Item -ItemType Directory -Force $Out | Out-Null
    $script:Results.Clear()
}

function Get-E2EResults { , $script:Results }
function Set-E2ESuite([string]$Name) { $script:CurrentSuite = $Name }

function Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    $script:Results.Add([pscustomobject]@{ Check = $Name; Ok = $Ok; Detail = $Detail; Suite = $script:CurrentSuite })
    Write-Host ("{0}  {1}{2}" -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Name, $(if ($Detail) { " - $Detail" } else { '' }))
}

function Grab([int]$X, [int]$Y, [int]$W, [int]$H) {
    $b = [Drawing.Bitmap]::new($W, $H)
    $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($X, $Y, 0, 0, [Drawing.Size]::new($W, $H)); $g.Dispose()
    $b
}

function Bytes([Drawing.Bitmap]$B) {
    $d = $B.LockBits([Drawing.Rectangle]::new(0, 0, $B.Width, $B.Height), 'ReadOnly', 'Format32bppArgb')
    $bytes = [byte[]]::new($d.Stride * $B.Height); [Runtime.InteropServices.Marshal]::Copy($d.Scan0, $bytes, 0, $bytes.Length)
    $B.UnlockBits($d); , $bytes
}

function Screen { [Windows.Forms.Screen]::PrimaryScreen.Bounds }

function Shot([string]$Name) {
    $s = Screen
    $bmp = Grab $s.X $s.Y $s.Width $s.Height; $bmp.Save((Join-Path $script:Out "$Name.png")); $bmp.Dispose()
}

# ERROR lines app.log got after byte $From (the app writes there what it showed or got back as an error).
function Get-AppLogErrors([string]$Path, [long]$From) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $fs = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        if ($fs.Length -lt $From) { $From = 0 }
        $null = $fs.Seek($From, [IO.SeekOrigin]::Begin)
        $text = [IO.StreamReader]::new($fs, [Text.Encoding]::UTF8).ReadToEnd()
    } finally { $fs.Dispose() }
    # Case-sensitive: WebView2's own lines ("...Error = 1412") aren't GpuVM's.
    $text -split "`r?`n" | Where-Object { $_ -cmatch ' ERROR ' }
}

function Wait-For([scriptblock]$Condition, [double]$Seconds = 15) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do { $r = & $Condition; if ($r) { return $r }; Start-Sleep -Milliseconds 300 } while ((Get-Date) -lt $deadline)
    & $Condition
}

# ---------- the app and its windows through UI Automation

# The app's process with its main window: .NET's MainWindowHandle is whichever titled window is on top, which can be
# the administrator prompt card or another small window of the app (all titled GpuVM).
function Get-App {
    $p = Get-Process gpuvm -ErrorAction SilentlyContinue | Where-Object MainWindowTitle -eq 'GpuVM' | Select-Object -First 1
    if (-not $p) { return $null }
    $main = $p.MainWindowHandle
    $area = 0
    foreach ($h in [E2E]::WindowsOf([uint32]$p.Id)) {
        $r = [E2E]::Rect($h)
        if ($r[2] -gt 100 -and -not [E2E]::Transparent($h) -and [long]$r[2] * $r[3] -gt $area) { $main = $h; $area = [long]$r[2] * $r[3] }
    }
    [pscustomobject]@{ Id = $p.Id; MainWindowHandle = $main; Responding = $p.Responding; Process = $p }
}

function Get-AppWindows([switch]$Small) {
    $app = Get-App
    if (-not $app) { return @() }
    foreach ($h in [E2E]::WindowsOf([uint32]$app.Id)) {
        $r = [E2E]::Rect($h)
        if ($r[2] -lt 20 -or $r[3] -lt 10) { continue }
        if ($Small -and $r[2] -ge 900) { continue }
        [pscustomobject]@{ Handle = $h; X = $r[0]; Y = $r[1]; W = $r[2]; H = $r[3] }
    }
}

# Clicks an element of one of GpuVM's small windows once it is there to click: its center on that very window (not on
# the transparent overlay over the picture, also GpuVM's) and still for a moment, as after the window follows a change
# of its content's size.
function Click-InWindow($Element, [IntPtr]$Window, [double]$Seconds = 3) {
    if (-not $Element) { return $false }
    $deadline = (Get-Date).AddSeconds($Seconds); $last = $null; $x = 0; $y = 0
    while ((Get-Date) -lt $deadline) {
        $r = try { $Element.Current.BoundingRectangle } catch { $null }
        if ($r -and $r.Width -gt 0 -and $r.Height -gt 0) {
            $x = [int]($r.X + $r.Width / 2); $y = [int]($r.Y + $r.Height / 2)
            $key = "$x,$y,$([int]$r.Width)"
            if ($key -eq $last -and [E2E]::RootAt($x, $y) -eq $Window) { [E2E]::Click($x, $y); return $true }
            $last = $key
        }
        Start-Sleep -Milliseconds 150
    }
    Write-Host "     click refused: $([E2E]::At($x, $y)) is over '$($Element.Current.Name)'"
    $false
}

function Get-Element([IntPtr]$Handle) { try { [Windows.Automation.AutomationElement]::FromHandle($Handle) } catch { $null } }

# A read that times out (WebView2 rebuilding its tree right after the window comes forward) finds nothing this time.
function Get-AllUnder($Root) {
    try { @($Root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) } catch { @() }
}

function Find-Named($Root, [string]$Pattern, $Type = $null) {
    if (-not $Root) { return $null }
    foreach ($e in (Get-AllUnder $Root)) {
        $c = $e.Current
        if ($c.Name -match $Pattern -and (-not $Type -or $c.ControlType -eq $Type)) { return $e }
    }
    $null
}

function Get-Texts($Root) {
    if (-not $Root) { return '' }
    ((Get-AllUnder $Root) | ForEach-Object { try { $_.Current.Name } catch { } } | Where-Object { $_ }) -join ' | '
}

function Invoke-Element($Element) {
    if (-not $Element) { return $false }
    $p = $null
    if ($Element.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    if ($Element.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select(); return $true }
    $r = $Element.Current.BoundingRectangle
    if ($r.Width -gt 0) { [E2E]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2)); return $true }
    $false
}

# A person's click on an element: the pointer goes to its center, which must belong to the expected process (a
# window over it would take the click), then presses.
function Click-Element($Element, [string]$Process = 'gpuvm') {
    if (-not $Element) { return $false }
    $r = $Element.Current.BoundingRectangle
    if ($r.Width -le 0 -or $r.Height -le 0) { return $false }
    $x = [int]($r.X + $r.Width / 2); $y = [int]($r.Y + $r.Height / 2)
    $at = [E2E]::ProcessNameAt($x, $y)
    if ($at -ne $Process -and -not ($Process -eq 'gpuvm' -and $at -eq 'msedgewebview2')) { Write-Host "     click refused: $at is over '$($Element.Current.Name)'"; return $false }
    # WebView2's own popups (menus, autofill suggestions) are msedgewebview2 windows: the point must be the element.
    if ($at -eq 'msedgewebview2' -and $Process -eq 'gpuvm') {
        $hit = try { [Windows.Automation.AutomationElement]::FromPoint([Windows.Point]::new($x, $y)) } catch { $null }
        $top = if ($hit) { "$($hit.Current.ControlType.ProgrammaticName -replace 'ControlType\.', '') '$($hit.Current.Name)' [$($hit.Current.ClassName)]" } else { 'nothing' }
        $mine = $false
        for ($i = 0; $hit -and $i -lt 12 -and -not $mine; $i++) {
            if ([Windows.Automation.Automation]::Compare($hit, $Element)) { $mine = $true }
            else { $hit = [Windows.Automation.TreeWalker]::RawViewWalker.GetParent($hit) }
        }
        if (-not $mine) { Write-Host "     click refused: $top is at the center of '$($Element.Current.Name)'"; return $false }
    }
    [E2E]::Click($x, $y)
    $true
}

function Get-MainElement { $app = Get-App; if ($app) { Get-Element $app.MainWindowHandle } }

# Whether the shell shows an icon of GpuVM's (by its hidden tray_icon_app window and id): UI Automation lists the tray's
# buttons only as untyped panes here.
if (-not ('E2ETray' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class E2ETray {
  [StructLayout(LayoutKind.Sequential)] struct NII { public uint cbSize; public IntPtr hWnd; public uint uID; public Guid guidItem; }
  [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref NII id, out RECT r);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string name);
  public static bool HasIcon(uint pid) {
    foreach (var parent in new[] { IntPtr.Zero, new IntPtr(-3) }) {
      IntPtr a = IntPtr.Zero;
      for (int i = 0; i < 4096; i++) {
        a = FindWindowEx(parent, a, "tray_icon_app", null); if (a == IntPtr.Zero) break;
        uint p; GetWindowThreadProcessId(a, out p); if (p != pid) continue;
        for (uint id = 0; id < 64; id++) { var n = new NII { cbSize = (uint)Marshal.SizeOf(typeof(NII)), hWnd = a, uID = id }; RECT r; if (Shell_NotifyIconGetRect(ref n, out r) == 0 && r.R > r.L) return true; }
      }
    }
    return false;
  }
}
'@
}
function Test-E2ETrayIcon { foreach ($p in @(Get-Process gpuvm -ErrorAction SilentlyContinue)) { if ([E2ETray]::HasIcon([uint32]$p.Id)) { return $true } }; $false }

# GpuVM's window process only (not the suite's MCP server, also gpuvm.exe), started again the way a person would:
# by the Task Scheduler, outside this elevated shell. The machines keep running.
# A classic Win32 box's button: PowerShell 7's UI Automation sees it as an untyped pane, so it is found by its class.
function Find-BoxButton($Box, [string]$Pattern) {
    if (-not $Box) { return $null }
    Get-AllUnder $Box | Where-Object { try { $_.Current.ClassName -eq 'Button' -and $_.Current.Name -match $Pattern } catch { $false } } | Select-Object -First 1
}

# A deletion the service wants confirmed: gpuvm.exe --consent (after UAC when the shell isn't elevated) shows what it
# deletes in a Yes/No box of its own. The box must name what this run deletes; then Yes is pressed, as the person would.
# A UAC prompt is the person's (secure desktop): it is reported, never answered.
function Confirm-GpuVMConsent([string]$Expect, [double]$Seconds = 20) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'gpuvm.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match '--consent' })) {
            foreach ($h in [E2E]::WindowsOf([uint32]$p.ProcessId)) {
                $box = Get-Element $h
                $yes = Find-BoxButton $box '^\W*(Yes|S.)\W*$'
                if (-not $yes) { continue }
                $text = Get-Texts $box
                if ($Expect -and $text -notmatch [regex]::Escape($Expect)) {
                    Write-Host "     the confirmation doesn't name ${Expect}: $text"
                    $no = Find-BoxButton $box '^\W*No\W*$'
                    $null = Invoke-Element $no
                    return $false
                }
                # A real click only on the box itself: GpuVM's main window is the same program and can cover it.
                if (-not (Click-InWindow $yes $h)) {
                    Write-Host '     the confirmation box is covered; answered through UI Automation'
                    $null = Invoke-Element $yes
                }
                return $true
            }
        }
        if (Get-Process consent -ErrorAction SilentlyContinue) { Write-Host '     a UAC prompt is open; only the person answers it' }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $deadline)
    $false
}

# GpuVM's commands through its console (gpuvm call), as the app sends them to the service. gpuvm.com, not gpuvm.exe:
# PowerShell waits for a console program and reads its output. With -Confirms, the command is a deletion and its
# confirmation box (naming that target) is answered while the console waits. What only the person decides (answers to
# agents and admin prompts, agent settings) is refused from the console: the suites do it in the app.
function Invoke-GpuVMCli([string]$Command, [hashtable]$Arguments = @{}, [string]$Confirms = '') {
    $cli = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.com'
    $json = $Arguments | ConvertTo-Json -Compress -Depth 10
    if (-not $Confirms) {
        $lines = @(& $cli call $Command $json 2>&1)
        $errors = @($lines | Where-Object { $_ -is [System.Management.Automation.ErrorRecord] } | ForEach-Object { "$_" })
        if ($LASTEXITCODE) { Write-Error "$Command failed: $(if ($errors.Count) { $errors[-1] } else { "exit $LASTEXITCODE" })"; return }
        $text = @($lines | Where-Object { $_ -isnot [System.Management.Automation.ErrorRecord] }) -join "`n"
        if ($text.Trim()) { $text | ConvertFrom-Json }
        return
    }
    $psi = [Diagnostics.ProcessStartInfo]::new($cli)
    foreach ($a in @('call', $Command, $json)) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $proc = [Diagnostics.Process]::Start($psi)
    $out = $proc.StandardOutput.ReadToEndAsync()
    $err = $proc.StandardError.ReadToEndAsync()
    $confirmed = $false
    $deadline = (Get-Date).AddMinutes(10)
    while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
        if (-not $confirmed) { $confirmed = Confirm-GpuVMConsent $Confirms 1 } else { Start-Sleep -Milliseconds 200 }
    }
    if (-not $proc.HasExited) { $proc.Kill($true); Write-Error "$Command didn't finish in 10 minutes"; return }
    $stderr = @($err.Result -split "`r?`n" | Where-Object { $_.Trim() })
    if ($proc.ExitCode) { Write-Error "$Command failed: $(if ($stderr.Count) { $stderr[-1] } else { "exit $($proc.ExitCode)" })"; return }
    if (-not $confirmed) { Write-Host "     $Command finished without showing its confirmation" }
    if ($out.Result.Trim()) { $out.Result | ConvertFrom-Json }
}

function Get-GpuVM { [CmdletBinding()] param([string]$Name) Invoke-GpuVMCli Get-GpuVM $(if ($Name) { @{ Name = $Name } } else { @{} }) }
function Invoke-GpuVMPower { [CmdletBinding()] param([string]$Name, [string]$Action) Invoke-GpuVMCli Invoke-GpuVMPower @{ Name = $Name; Action = $Action } }
function Remove-GpuVM { [CmdletBinding(SupportsShouldProcess)] param([string]$Name, [switch]$DeleteDisk) Invoke-GpuVMCli Remove-GpuVM @{ Name = $Name; DeleteDisk = [bool]$DeleteDisk } -Confirms $Name }
function Remove-GpuVMDisposable { [CmdletBinding(SupportsShouldProcess)] param([string]$Name) Invoke-GpuVMCli Remove-GpuVMDisposable @{ Name = $Name } }
function Get-GpuVMSharedDisk { [CmdletBinding()] param() Invoke-GpuVMCli Get-GpuVMSharedDisk }
function Remove-GpuVMSharedDisk { [CmdletBinding(SupportsShouldProcess)] param([string]$Name) Invoke-GpuVMCli Remove-GpuVMSharedDisk @{ Name = $Name } -Confirms $Name }
function Get-GpuVMAdminPrompt { [CmdletBinding()] param() Invoke-GpuVMCli Get-GpuVMAdminPrompt }
function Get-GpuVMAgentSettings { [CmdletBinding()] param() Invoke-GpuVMCli Get-GpuVMAgentSettings }
function Get-GpuVMViewerSandbox { [CmdletBinding()] param([string]$Name) Invoke-GpuVMCli Get-GpuVMViewerSandbox @{ Name = $Name } }

# Where GpuVM keeps its machines: the installed base profile says.
function Get-GpuVMMachinesRoot {
    $base = Get-Content -Raw -LiteralPath (Join-Path $env:ProgramFiles 'GpuVM\gpuvm\profiles\base.json') | ConvertFrom-Json
    $base.vm.root
}

# Everything a run leaves on the PC, found by the names the suites give it; returns the machines it removed.
function Clear-E2ELeftovers([string]$Template, [string[]]$Keep = @()) {
    $pattern = "^($([regex]::Escape($Template))-[0-9a-f]{6}|e2e-[0-9a-f]{6}(-r)?)$"
    $removed = [System.Collections.Generic.List[string]]::new()
    foreach ($vm in @(Get-GpuVM -ErrorAction SilentlyContinue | Where-Object { $_.Name -match $pattern -and $Keep -notcontains $_.Name })) {
        Write-Host "removing leftover $($vm.Name)"
        $removed.Add($vm.Name)
        if ([string]$vm.State -ne 'Off') { Invoke-GpuVMPower -Name $vm.Name -Action TurnOff -ErrorAction SilentlyContinue 6>$null | Out-Null }
        if ($vm.Name -like "$Template-*") {
            # A disposable deletes itself once off; removed here only if it is still there.
            $gone = Wait-For { -not @(Get-GpuVM -Name $vm.Name -ErrorAction SilentlyContinue | Where-Object Name).Count } 15
            if (-not $gone) { Remove-GpuVMDisposable -Name $vm.Name -Confirm:$false -ErrorAction SilentlyContinue 6>$null | Out-Null }
        }
        else { Remove-GpuVM -Name $vm.Name -DeleteDisk -Confirm:$false -ErrorAction SilentlyContinue 6>$null | Out-Null }
    }
    $root = Get-GpuVMMachinesRoot
    foreach ($dir in @(Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match $pattern -and $Keep -notcontains $_.Name })) {
        if (Get-GpuVM -Name $dir.Name -ErrorAction SilentlyContinue) { continue }
        Write-Host "removing leftover folder $($dir.FullName)"
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
    }
    foreach ($disk in @(Get-GpuVMSharedDisk -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^e2e-[0-9a-f]{6}$' })) {
        Write-Host "removing shared disk $($disk.Name)"
        Remove-GpuVMSharedDisk -Name $disk.Name -Confirm:$false -ErrorAction SilentlyContinue 6>$null | Out-Null
    }
    Get-ScheduledTask -TaskName 'GpuVM-e2e-run-*' -ErrorAction SilentlyContinue | Unregister-ScheduledTask -Confirm:$false -ErrorAction SilentlyContinue
    $removed
}

function Restart-E2EApp([string]$Exe = 'C:\Program Files\GpuVM\gpuvm.exe') {
    $app = Get-Process gpuvm -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero -or $_.MainWindowTitle }
    $mcp = @(Get-CimInstance Win32_Process -Filter "Name = 'gpuvm.exe'" | Where-Object { $_.CommandLine -match '--mcp' } | ForEach-Object { $_.ProcessId })
    foreach ($p in @(Get-Process gpuvm -ErrorAction SilentlyContinue)) { if ($mcp -notcontains $p.Id) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }
    Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 800
    $name = 'GpuVM-e2e-run-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    Register-ScheduledTask -TaskName $name -Action (New-ScheduledTaskAction -Execute $Exe) -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries) | Out-Null
    Start-ScheduledTask -TaskName $name
    Start-Sleep -Seconds 2
    Unregister-ScheduledTask -TaskName $name -Confirm:$false
    $app = Wait-For { Get-App } 30
    # Started by a task, the window can open behind the program in front; a person starting it would see it in front.
    if ($app) { [E2EFront]::To($app.MainWindowHandle) }
}

# The page itself shows in UI Automation (not only the window's frame and its "Chrome Legacy Window").
function Test-E2EPageReadable {
    $m = Get-MainElement
    if (-not $m) { return $false }
    try { [bool]($m.FindFirst([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Document))) } catch { $false }
}

# WebView2 sometimes stops answering UI Automation (calls time out for minutes) while the page looks right; a click on
# the window's title bar, as a person would give, wakes it. True when the page answers afterwards.
function Restore-E2EPage {
    if (Test-E2EPageReadable) { return $true }
    $app = Get-App
    if (-not $app) { return $false }
    [E2EFront]::To($app.MainWindowHandle)
    $r = [E2E]::Rect($app.MainWindowHandle)
    if ([E2E]::RootAt($r[0] + [int]($r[2] / 2), $r[1] + 14) -eq $app.MainWindowHandle) { [E2E]::Click($r[0] + [int]($r[2] / 2), $r[1] + 14) }
    [bool](Wait-For { Test-E2EPageReadable } 10)
}

function Get-Notch {
    foreach ($w in Get-AppWindows -Small) {
        $root = Get-Element $w.Handle
        if (-not $root) { continue }
        $bar = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::StatusBar))
        if (-not $bar -or $bar.Current.ClassName -notmatch '^sn\b') { continue }
        $r = $bar.Current.BoundingRectangle
        return [pscustomobject]@{ Text = (Get-Texts $bar); X = [int]$r.X; Y = [int]$r.Y; W = [int]$r.Width; H = [int]$r.Height }
    }
    $null
}

function Wait-Notch([string]$Pattern, [double]$Seconds = 15) {
    $n = Wait-For { $x = Get-Notch; if ($x -and $x.Text -match $Pattern) { $x } } $Seconds
    if ($n) { $n } else { Get-Notch }
}

function Check-Drawn([string]$Name, $Notch) {
    if (-not $Notch -or $Notch.W -lt 20 -or $Notch.H -lt 10) { Check "$Name is drawn" $false 'not on screen'; return }
    # Measured again a moment later: the window follows a change of the notch's size a little after its content.
    foreach ($wait in 400, 1100) {
        Start-Sleep -Milliseconds $wait
        $bmp = Grab ($Notch.X + 4) ($Notch.Y + 4) ($Notch.W - 8) ($Notch.H - 8)
        $t = [E2E]::Tones((Bytes $bmp)); $bmp.Save((Join-Path $script:Out "$($Name -replace '\W','-').png")); $bmp.Dispose()
        $drawn = $t[0] -ge 0.45 -and $t[1] -le 0.25
        if ($drawn) { break }
        Write-Host ("     INFO  {0}: not drawn yet after {1} ms (dark {2:P0})" -f $Name, $wait, $t[0])
    }
    Check "$Name is drawn" $drawn ("dark {0:P0}, light {1:P0}" -f $t[0], $t[1])
    $l = $Notch.X + 1; $t = $Notch.Y + 1; $r = $Notch.X + $Notch.W - 2; $b = $Notch.Y + $Notch.H - 2
    $corners = @(@($l, $t), @($r, $t), @($l, $b), @($r, $b))
    $pale = @($corners | Where-Object { [E2E]::Pale($_[0], $_[1]) }).Count
    Check "$Name has no pale box around it" ($pale -eq 0) "$pale of 4 corners pale"
}

# Films the screen at half size while $Action runs; fails on a short-lived white patch or a captioned GpuVM window.
# -PictureChanges: the machine's own picture changes meanwhile, so only patches against the frames around them count.
# -TopShare: only that share of the screen from the top is filmed (where a dock drops in, away from the machine's own windows).
function Check-NoFlash([string]$Name, [scriptblock]$Action, [int]$Milliseconds = 2500, [switch]$PictureChanges, [double]$TopShare = 1.0) {
    $s = Screen
    $h = [int]($s.Height * $TopShare)
    $half = { $f = Grab $s.X $s.Y $s.Width $h; $x = [Drawing.Bitmap]::new($f, [int]($s.Width / 2), [int]($h / 2)); $f.Dispose(); $x }
    $frames = [System.Collections.Generic.List[System.Drawing.Bitmap]]::new()
    $frames.Add((& $half))
    $app = Get-App
    & $Action
    $sw = [Diagnostics.Stopwatch]::StartNew(); $captions = 0
    while ($sw.ElapsedMilliseconds -lt $Milliseconds) { $frames.Add((& $half)); if ($app) { $captions = [Math]::Max($captions, [E2E]::Captioned([uint32]$app.Id)) } }
    $raw = @($frames | ForEach-Object { , (Bytes $_) })
    $stride = [int]($s.Width / 2) * 4
    $firstMask = [E2E]::PaleMask($raw[0], $stride); $lastMask = [E2E]::PaleMask($raw[$raw.Count - 1], $stride)
    $worst = 0; $at = -1; $dark = 0; $darkAt = -1
    for ($i = 1; $i -lt $frames.Count - 2; $i++) {
        # Against the frames around it, and against the start and the end: a patch that lasts several frames is still a flash.
        $f = [E2E]::Flash($raw[$i - 1], $raw[$i], $raw[$i + 2], $stride)
        if (-not $PictureChanges) { $f = [Math]::Max($f, [E2E]::Lasting($firstMask, $raw[$i], $raw[$i + 1], $raw[$i + 2], $lastMask, $stride)) }
        if ($f -gt $worst) { $worst = $f; $at = $i }
        $k = [E2E]::FlashBlack($raw[$i - 1], $raw[$i], $raw[$i + 2], $stride)
        if ($k -gt $dark) { $dark = $k; $darkAt = $i }
    }
    if ($at -ge 0) { $frames[$at].Save((Join-Path $script:Out "$($Name -replace '\W','-')-worst.png")) }
    if ($darkAt -ge 0) { $frames[$darkAt].Save((Join-Path $script:Out "$($Name -replace '\W','-')-black.png")) }
    $frames | ForEach-Object { $_.Dispose() }
    Check "$Name flashes nothing white" ($worst -lt 12) "$($frames.Count) frames, largest short-lived pale patch $worst blocks"
    Check "$Name flashes nothing black" ($dark -lt 40) "largest short-lived black patch $dark blocks"
    Check "$Name shows no GpuVM title bar" ($captions -eq 0) "$captions captioned window(s)"
}

# ---------- an agent: an MCP session of GpuVM's own server

function Start-Mcp([string]$Exe = 'C:\Program Files\GpuVM\gpuvm.exe', [string]$Name = 'E2e') {
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe, '--mcp')
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.UseShellExecute = $false
    $psi.StandardOutputEncoding = [Text.UTF8Encoding]::new($false); $psi.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $p = [Diagnostics.Process]::new(); $p.StartInfo = $psi
    $log = if ($script:Out) { Join-Path $script:Out "mcp-$Name.log" } else { Join-Path ([IO.Path]::GetTempPath()) "gpuvm-e2e-mcp-$Name.log" }
    # Shared: a suite that restarts the service opens a second session onto the same log.
    $writer = [IO.StreamWriter]::new([IO.FileStream]::new($log, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite)); $writer.AutoFlush = $true
    $null = Register-ObjectEvent -InputObject $p -EventName ErrorDataReceived -MessageData $writer -Action { if ($null -ne $EventArgs.Data) { $Event.MessageData.WriteLine($EventArgs.Data) } }
    $null = $p.Start()
    $p.BeginErrorReadLine()
    $s = [pscustomobject]@{ Process = $p; Id = 0; Log = $log; Pending = $null }
    Send-Mcp $s 'initialize' @{ protocolVersion = '2025-06-18'; capabilities = @{}; clientInfo = @{ name = $Name; version = '1' } } | Out-Null
    Send-Mcp $s 'notifications/initialized' $null -Notify
    $s
}

function Send-Mcp($Session, [string]$Method, $Params, [switch]$Notify, [switch]$NoWait) {
    $msg = [ordered]@{ jsonrpc = '2.0'; method = $Method }
    if ($null -ne $Params) { $msg.params = $Params }
    if (-not $Notify) { $Session.Id++; $msg.id = $Session.Id }
    $Session.Process.StandardInput.WriteLine(($msg | ConvertTo-Json -Depth 10 -Compress)); $Session.Process.StandardInput.Flush()
    if ($Notify) { return }
    if ($NoWait) { return $Session.Id }
    Receive-Mcp $Session $Session.Id
}

# One reader for the session (suites read with timeouts through the same pending task, never two reads at once).
# Answers to other calls still in flight are kept for their own Receive-Mcp.
function Receive-Mcp($Session, [int]$Id, [double]$Seconds = 600) {
    if ($Session.PSObject.Properties.Name -notcontains 'Stash') { $Session | Add-Member -NotePropertyName Stash -NotePropertyValue @{} }
    if ($Session.Stash.ContainsKey($Id)) { $r = $Session.Stash[$Id]; $Session.Stash.Remove($Id); return $r }
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ($true) {
        if (-not $Session.Pending) { $Session.Pending = $Session.Process.StandardOutput.ReadLineAsync() }
        $left = [int][Math]::Max(0, ($deadline - (Get-Date)).TotalMilliseconds)
        if (-not $Session.Pending.Wait($left)) { throw "No answer from the MCP server in $Seconds s." }
        $line = $Session.Pending.Result; $Session.Pending = $null
        if ($null -eq $line) { throw 'The MCP server closed.' }
        $r = $line | ConvertFrom-Json
        if ($r.id -eq $Id) { return $r }
        if ($null -ne $r.id) { $Session.Stash[[int]$r.id] = $r }
    }
}

# Notepad's Save follows the machine's display language (Spanish "Guardar" is Ctrl+G; Ctrl+S does nothing there).
$script:SaveKeys = @{}
function Get-SaveKey($Session, [string]$Machine) {
    if (-not $script:SaveKeys[$Machine]) {
        $t = Invoke-Tool $Session 'run' @{ machine = $Machine; command = '(Get-UICulture).TwoLetterISOLanguageName' }
        $script:SaveKeys[$Machine] = if ($t -match '(?m)^es\s*$') { 'ctrl+g' } else { 'ctrl+s' }
    }
    $script:SaveKeys[$Machine]
}

# Select all follows it too: Spanish Notepad opens a file with Ctrl+A ("Abrir") and selects all with Ctrl+E.
function Get-SelectAllKey($Session, [string]$Machine) { if ((Get-SaveKey $Session $Machine) -eq 'ctrl+g') { 'ctrl+e' } else { 'ctrl+a' } }

# The Save dialog's path autocomplete can take an Enter, as it does for a person. A dialog that opened slowly may have
# missed the typed path: then its File name box is filled and Save pressed through UI Automation, as an agent would.
function Complete-SaveDialog($Session, [string]$Machine, [string]$Path) {
    for ($i = 0; $i -lt 3; $i++) {
        $front = Invoke-Tool $Session 'ui_tree' @{ machine = $Machine; interactiveOnly = $false; maxNodes = 120 }
        if ($front -notmatch '(?m)^\S+ window "(Guardar como|Save As)"') { return }
        $name = [regex]::Match($front, '(?m)^(\S+) (edit|combobox) "(Nombre|File name)[^"]*"[^\n]*setValue')
        if ($Path -and $name.Success) {
            $null = Invoke-Tool $Session 'ui_invoke' @{ machine = $Machine; id = $name.Groups[1].Value; action = 'setValue'; value = $Path }
            $save = [regex]::Match($front, '(?m)^(\S+) button "(Guardar|Save)"')
            if ($save.Success) { $null = Invoke-Tool $Session 'ui_invoke' @{ machine = $Machine; id = $save.Groups[1].Value; action = 'invoke' }; Start-Sleep -Milliseconds 1500; continue }
        }
        $null = Invoke-Tool $Session 'key' @{ machine = $Machine; keys = 'enter'; delayMs = 1500 }
    }
}

function Text-Of($Reply) { (@($Reply.result.content) | Where-Object type -eq 'text' | ForEach-Object text) -join ' ' }

function Invoke-Tool($Session, [string]$Name, [hashtable]$Arguments = @{}) { Text-Of (Send-Mcp $Session 'tools/call' @{ name = $Name; arguments = $Arguments }) }

function Start-Tool($Session, [string]$Name, [hashtable]$Arguments = @{}) { Send-Mcp $Session 'tools/call' @{ name = $Name; arguments = $Arguments } -NoWait }

# The shared disposable machine, created by the agent session and open in the viewer for the person.
function Use-Machine($Ctx) {
    # A disposable machine that was turned off is gone: the next suite makes a new one.
    if ($Ctx.Machine -and -not (Get-GpuVM -Name $Ctx.Machine -ErrorAction SilentlyContinue)) { $Ctx.Machine = $null }
    if (-not $Ctx.Machine) {
        $created = Invoke-Tool $Ctx.Mcp 'create_disposable' @{ template = $Ctx.Template; task = 'End-to-end suite' }
        $Ctx.Machine = if ($created -match '^Created disposable machine') { [regex]::Match($created, "$($Ctx.Template)-[0-9a-f]{6}").Value } else { $null }
        Check 'agent creates a disposable machine' ([bool]$Ctx.Machine) $created
        if (-not $Ctx.Machine) { throw 'No machine to test on.' }
    }
    $opened = Invoke-Tool $Ctx.Mcp 'open_viewer' @{ machine = $Ctx.Machine; waitSeconds = 180 }
    # A service that restarted forgot which machine the session holds, and taking it again asks the person: the old
    # disposable goes and the session makes a new one (making one asks nobody).
    if ($opened -match 'first with take_machine') {
        $old = $Ctx.Machine
        Invoke-GpuVMPower -Name $old -Action TurnOff -ErrorAction SilentlyContinue | Out-Null
        $gone = Wait-For { -not @(Get-GpuVM -Name $old -ErrorAction SilentlyContinue | Where-Object Name).Count } 15
        if (-not $gone) { try { Remove-GpuVMDisposable -Name $old -Confirm:$false -ErrorAction SilentlyContinue 6>$null | Out-Null } catch { } }
        $Ctx.Machine = $null
        return Use-Machine $Ctx
    }
    if ($opened -notmatch 'now sees|already shows') { Check 'agent opens the viewer' $false $opened; throw "The viewer didn't open: $opened" }
    $Ctx.Machine
}

function Stop-Mcp($Session) { try { $Session.Process.StandardInput.Close(); $null = $Session.Process.WaitForExit(5000) } catch { } }

if (-not ('E2EFront' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class E2EFront {
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  public static void To(IntPtr h) { keybd_event(0x12, 0, 0, IntPtr.Zero); SetForegroundWindow(h); keybd_event(0x12, 0, 2, IntPtr.Zero); }
}
'@
}

# Between suites: the agent gets the machine back and GpuVM goes Home, as a person would leave it.
function Reset-E2EApp($Ctx) {
    $viewer = Get-Process GpuVMViewer -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
    if (-not $viewer) { return }
    $front = {
        for ($i = 0; $i -lt 3 -and [E2E]::Foreground() -notlike 'GpuVMViewer/*'; $i++) { [E2EFront]::To($viewer.MainWindowHandle); Start-Sleep -Milliseconds 400 }
        [E2E]::Foreground() -like 'GpuVMViewer/*'
    }
    if ($Ctx.Machine -and $Ctx.Mcp -and (Invoke-Tool $Ctx.Mcp 'list_machines') -match "$([regex]::Escape($Ctx.Machine))[^\n]*paused") {
        if (& $front) { [E2E]::Combo([byte][char]'A') }
        $null = Invoke-Tool $Ctx.Mcp 'wait_for_person' @{ machine = $Ctx.Machine; waitSeconds = 10 }
    }
    $s = Screen
    $r = [E2E]::Rect($viewer.MainWindowHandle)
    if ([E2EFront]::IsWindowVisible($viewer.MainWindowHandle) -and $r[2] -ge $s.Width -and $r[3] -ge $s.Height -and (& $front)) {
        [E2E]::Combo([byte][char]'H')
        $null = Wait-For { -not [E2EFront]::IsWindowVisible($viewer.MainWindowHandle) } 8
    }
}

Export-ModuleMember -Function * -Variable Results
