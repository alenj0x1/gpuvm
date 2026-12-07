#Requires -Version 7.3
# Helpers of the real layer: the installed app's identity, checks and their record, the app's windows (UI Automation
# and per-window capture), real input, an MCP session of GpuVM's own server, the service's console, and the PC's logs.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, UIAutomationClient, UIAutomationTypes, WindowsBase

if (-not ('RealWin' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Threading.Thread, System.Diagnostics.Process, System.Collections, System.Runtime, System.Runtime.InteropServices, System.ComponentModel.Primitives, System.Linq, System.Private.Windows.GdiPlus, System.Private.Windows.Core @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic;
public static class RealWin {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUT p);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr h);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }
  struct LASTINPUT { public uint Size; public uint Time; }

  // A person's click: the pointer arrives first (moves over the window), then presses.
  public static void Click(int x, int y) { SetCursorPos(x - 40, y - 30); System.Threading.Thread.Sleep(80); for (int i = 1; i <= 8; i++) { SetCursorPos(x - 40 + 5 * i, y - 30 + (30 * i) / 8); System.Threading.Thread.Sleep(15); } System.Threading.Thread.Sleep(150); mouse_event(2,0,0,0,IntPtr.Zero); System.Threading.Thread.Sleep(40); mouse_event(4,0,0,0,IntPtr.Zero); }
  // The viewer (SDL) reads scan codes.
  static void Key(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(30); }
  // Ctrl+Alt+Shift+key, the viewer's shortcuts.
  public static void Combo(byte key) { byte[] mods = {0x11, 0x12, 0x10}; foreach (var m in mods) Key(m, false); Key(key, false); Key(key, true); for (int i = 2; i >= 0; i--) Key(mods[i], true); }

  // Milliseconds since the last mouse or keyboard input of anyone on this desktop.
  public static long IdleMs() { var l = new LASTINPUT { Size = 8 }; GetLastInputInfo(ref l); return (long)(uint)(Environment.TickCount - (int)l.Time); }

  public static uint Pid(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
  public static string Describe(IntPtr h) { uint pid = Pid(h); var c = new StringBuilder(128); GetClassName(h, c, 128); string name = "?"; try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {} return name + "/" + c; }
  public static IntPtr RootAt(int x, int y) { var p = new POINT { X = x, Y = y }; return GetAncestor(WindowFromPoint(p), 2); }
  public static string ProcessAt(int x, int y) { try { return System.Diagnostics.Process.GetProcessById((int)Pid(RootAt(x, y))).ProcessName; } catch { return "?"; } }
  public static string Foreground() { return Describe(GetForegroundWindow()); }
  public static int[] Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  public static IntPtr[] WindowsOf(uint pid) { var list = new List<IntPtr>(); EnumWindows((h, l) => { if (Pid(h) == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero); return list.ToArray(); }
  // GpuVM's overlays and cards are transparent (WS_EX_NOREDIRECTIONBITMAP); its main window isn't.
  // A dialog button pressed the way its dialog hears a click (WM_COMMAND with BN_CLICKED).
  public static bool PressDialogButton(IntPtr button) { var d = GetParent(button); return d != IntPtr.Zero && PostMessage(d, 0x0111, (IntPtr)(GetDlgCtrlID(button) & 0xffff), button); }
  public static bool Transparent(IntPtr h) { return ((long)GetWindowLongPtr(h, -20) & 0x200000) != 0; }

  // Brings a window forward without a synthetic Alt (which can leave a window in its menu loop).
  public static bool Front(IntPtr h) {
    IntPtr fg = GetForegroundWindow(); uint pid; uint fgThread = GetWindowThreadProcessId(fg, out pid), me = GetCurrentThreadId();
    bool attached = fgThread != me && AttachThreadInput(me, fgThread, true);
    try { BringWindowToTop(h); SetForegroundWindow(h); } finally { if (attached) AttachThreadInput(me, fgThread, false); }
    return GetForegroundWindow() == h;
  }

  // The window's own content, as Windows composes it (PW_RENDERFULLCONTENT), whatever covers it on screen.
  public static System.Drawing.Bitmap Capture(IntPtr h) {
    var r = Rect(h); if (r[2] <= 0 || r[3] <= 0) return null;
    var b = new System.Drawing.Bitmap(r[2], r[3]);
    using (var g = System.Drawing.Graphics.FromImage(b)) { IntPtr dc = g.GetHdc(); bool ok = PrintWindow(h, dc, 2); g.ReleaseHdc(dc); if (!ok) { b.Dispose(); return null; } }
    return b;
  }

  // Share of dark pixels, of distinct coarse colors and the brightness spread in a bitmap: a black or one-color
  // frame has no spread and one or two colors.
  public static double[] Picture(System.Drawing.Bitmap b) {
    var d = b.LockBits(new System.Drawing.Rectangle(0, 0, b.Width, b.Height), System.Drawing.Imaging.ImageLockMode.ReadOnly, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
    var px = new byte[d.Stride * b.Height]; Marshal.Copy(d.Scan0, px, 0, px.Length); b.UnlockBits(d);
    var colors = new HashSet<int>(); int dark = 0, n = 0; double sum = 0, sq = 0;
    for (int i = 0; i + 3 < px.Length; i += 4 * 7) { int s = px[i] + px[i+1] + px[i+2]; if (s < 60) dark++; n++; sum += s; sq += (double)s * s; colors.Add((px[i] >> 4) | ((px[i+1] >> 4) << 4) | ((px[i+2] >> 4) << 8)); }
    double mean = sum / n; return new[] { (double)dark / n, colors.Count, Math.Sqrt(Math.Max(0, sq / n - mean * mean)) };
  }
}
public static class RealToken {
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint a, bool i, int pid);
  [DllImport("advapi32.dll")] static extern bool OpenProcessToken(IntPtr p, uint a, out IntPtr t);
  [DllImport("advapi32.dll")] static extern bool GetTokenInformation(IntPtr t, int c, IntPtr buf, int len, out int ret);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthority(IntPtr sid, uint i);
  [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  static IntPtr Info(int pid, int cls, out IntPtr token) {
    token = IntPtr.Zero; IntPtr p = OpenProcess(0x1000, false, pid); if (p == IntPtr.Zero) return IntPtr.Zero;
    try { if (!OpenProcessToken(p, 8, out token)) return IntPtr.Zero; int n; GetTokenInformation(token, cls, IntPtr.Zero, 0, out n); if (n <= 0) return IntPtr.Zero;
      IntPtr buf = Marshal.AllocHGlobal(n); if (!GetTokenInformation(token, cls, buf, n, out n)) { Marshal.FreeHGlobal(buf); return IntPtr.Zero; } return buf; }
    finally { CloseHandle(p); }
  }
  // 1 in an AppContainer, 0 not, -1 unreadable.
  public static int AppContainer(int pid) { IntPtr t; IntPtr b = Info(pid, 29, out t); try { return b == IntPtr.Zero ? -1 : Marshal.ReadInt32(b); } finally { if (b != IntPtr.Zero) Marshal.FreeHGlobal(b); if (t != IntPtr.Zero) CloseHandle(t); } }
  // The mandatory integrity level's RID (0x1000 Low), -1 unreadable.
  public static int Integrity(int pid) { IntPtr t; IntPtr b = Info(pid, 25, out t); try { if (b == IntPtr.Zero) return -1; IntPtr sid = Marshal.ReadIntPtr(b); int c = Marshal.ReadByte(GetSidSubAuthorityCount(sid)); return Marshal.ReadInt32(GetSidSubAuthority(sid, (uint)(c - 1))); } finally { if (b != IntPtr.Zero) Marshal.FreeHGlobal(b); if (t != IntPtr.Zero) CloseHandle(t); } }
}
'@
}

# ---------- the installed app

function Get-RepoRoot { (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path }

# What the installer is built from: the app without its tests, and the folders it bundles. viewer\ and sunshine\ are
# prebuilt programs outside git; their VERSION files are recorded with the installed files instead.
function Get-AppSourcePaths {
    'app/host', 'app/src', 'app/src-tauri', 'app/public', 'app/scripts', 'app/index.html', 'app/package.json',
    'app/package-lock.json', 'app/tsconfig.json', 'app/vite.config.ts', 'apps', 'guest', 'profiles', 'templates', 'streaming'
}

# The git object id of each source path at a commit: equal ids mean the same sources.
function Get-AppSourceIds([string]$Rev = 'HEAD') {
    $repo = Get-RepoRoot
    $ids = [ordered]@{}
    foreach ($p in Get-AppSourcePaths) { $ids[$p] = (git -C $repo rev-parse "${Rev}:$p").Trim() }
    $ids
}

function Get-InstalledHashes {
    $dir = Join-Path $env:ProgramFiles 'GpuVM'
    $h = [ordered]@{}
    foreach ($f in 'gpuvm.exe', 'gpuvm-host.exe', 'gpuvm.com') { $h[$f] = (Get-FileHash -LiteralPath (Join-Path $dir $f)).Hash }
    foreach ($f in 'viewer', 'sunshine') {
        $v = Join-Path $dir "gpuvm\$f\VERSION"
        $h["$f VERSION"] = if (Test-Path -LiteralPath $v) { (Get-Content -Raw -LiteralPath $v).Trim() } else { $null }
    }
    $h
}

# An exe's hash with Tauri's bundle-type marker set back to unknown, as the build leaves it.
function Get-NormalizedExeHash([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $marker = [Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_')
    $text = [Text.Encoding]::Latin1.GetString($bytes)
    $at = $text.IndexOf([Text.Encoding]::Latin1.GetString($marker), [StringComparison]::Ordinal)
    if ($at -ge 0) { [Text.Encoding]::ASCII.GetBytes('UNK').CopyTo($bytes, $at + $marker.Length) }
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
}

# Whether the installed programs are the build tests/real/install.ps1 recorded, and that build's sources are HEAD's.
# Returns the reason they aren't, or $null.
function Test-InstalledIsHead {
    $path = Join-Path $PSScriptRoot '.installed.json'
    if (-not (Test-Path -LiteralPath $path)) { return 'no record of an install from this checkout (run tests/real/install.ps1)' }
    $rec = Get-Content -Raw -LiteralPath $path | ConvertFrom-Json -AsHashtable
    $now = Get-InstalledHashes
    $changed = @($now.Keys | Where-Object { $rec.files[$_] -ne $now[$_] })
    if ($changed.Count) { return "the installed $($changed -join ', ') changed since the recorded install of $($rec.commit.Substring(0, 8))" }
    $head = Get-AppSourceIds 'HEAD'
    $differ = @($head.Keys | Where-Object { $rec.sources[$_] -ne $head[$_] })
    if ($differ.Count) { return "the install is $($rec.commit.Substring(0, 8)); HEAD's $($differ -join ', ') differ" }
    $dirty = @(git -C (Get-RepoRoot) status --porcelain -- (Get-AppSourcePaths) | Where-Object { $_ })
    if ($dirty.Count) { return "uncommitted changes in the app's sources: $($dirty -join '; ')" }
    $null
}

# ---------- checks

$script:Results = [System.Collections.Generic.List[object]]::new()
$script:Out = $null
$script:Step = ''

function Start-RealRun([string]$Out) { $script:Out = $Out; New-Item -ItemType Directory -Force $Out | Out-Null; $script:Results.Clear() }
function Get-RealResults { $script:Results.ToArray() }
function Get-RealOut { $script:Out }

function Write-Real([string]$Text) { Write-Host ("{0}  {1}" -f (Get-Date -Format 'HH:mm:ss'), $Text) }

# Outcome: PASS, FAIL, or NOTRUN (a step the PC couldn't give it, never a pass).
function Check([string]$Id, [string]$Name, [bool]$Ok, [string]$Detail = '') {
    $script:Results.Add([pscustomobject]@{ Id = $Id; Check = $Name; Outcome = $(if ($Ok) { 'PASS' } else { 'FAIL' }); Detail = $Detail; At = (Get-Date).ToString('HH:mm:ss') })
    Write-Real ("{0}  {1,-4} {2}{3}" -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Id, $Name, $(if ($Detail) { " - $Detail" } else { '' }))
}

function NotRun([string]$Id, [string]$Name, [string]$Why) {
    $script:Results.Add([pscustomobject]@{ Id = $Id; Check = $Name; Outcome = 'NOTRUN'; Detail = $Why; At = (Get-Date).ToString('HH:mm:ss') })
    Write-Real "NOTRUN $Id $Name - $Why"
}

# A wait is a condition with a deadline; the last value of the condition is returned (falsy when it never held).
function Wait-For([scriptblock]$Condition, [double]$Seconds = 15, [int]$EveryMs = 300) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do { $r = & $Condition; if ($r) { return $r }; Start-Sleep -Milliseconds $EveryMs } while ((Get-Date) -lt $deadline)
    & $Condition
}

function Save-Bitmap($Bitmap, [string]$Name) { if ($Bitmap -and $script:Out) { $Bitmap.Save((Join-Path $script:Out "$Name.png")) } }

# ---------- the app's windows

# GpuVM's window process with its main window: the largest visible window that isn't a transparent overlay (.NET's
# MainWindowHandle is whichever titled window is on top, maybe a card).
function Get-App {
    $mcp = @(Get-CimInstance Win32_Process -Filter "Name = 'gpuvm.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match '--(mcp|consent)' } | ForEach-Object ProcessId)
    foreach ($p in @(Get-Process gpuvm -ErrorAction SilentlyContinue | Where-Object { $mcp -notcontains $_.Id })) {
        $main = [IntPtr]::Zero; $area = 0
        foreach ($h in [RealWin]::WindowsOf([uint32]$p.Id)) {
            $r = [RealWin]::Rect($h)
            if ($r[2] -gt 400 -and -not [RealWin]::Transparent($h) -and [long]$r[2] * $r[3] -gt $area) { $main = $h; $area = [long]$r[2] * $r[3] }
        }
        return [pscustomobject]@{ Id = $p.Id; Main = $main; Process = $p }
    }
    $null
}

function Get-AppWindows {
    $app = Get-App
    if (-not $app) { return }
    foreach ($h in [RealWin]::WindowsOf([uint32]$app.Id)) {
        if ($h -eq $app.Main) { continue }
        $r = [RealWin]::Rect($h)
        if ($r[2] -lt 20 -or $r[3] -lt 10) { continue }
        [pscustomobject]@{ Handle = $h; X = $r[0]; Y = $r[1]; W = $r[2]; H = $r[3] }
    }
}

function Get-Element([IntPtr]$Handle) { try { [Windows.Automation.AutomationElement]::FromHandle($Handle) } catch { $null } }

# A read that times out (WebView2 rebuilding its tree) finds nothing this time.
function Get-AllUnder($Root) { if (-not $Root) { return @() }; try { @($Root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) } catch { @() } }

function Find-Named($Root, [string]$Pattern, $Type = $null) {
    foreach ($e in (Get-AllUnder $Root)) {
        try { $c = $e.Current; if ($c.Name -match $Pattern -and (-not $Type -or $c.ControlType -eq $Type)) { return $e } } catch { }
    }
    $null
}

function Get-Texts($Root) { ((Get-AllUnder $Root) | ForEach-Object { try { $_.Current.Name } catch { } } | Where-Object { $_ }) -join ' | ' }

function Invoke-Element($Element) {
    if (-not $Element) { return $false }
    $p = $null
    try {
        if ($Element.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    } catch { Write-Real "     couldn't invoke '$($Element.Current.Name)': $($_.Exception.Message)" }
    $false
}

# A person's click on an element of one of GpuVM's windows, once it is there to click: its centre still for a moment
# and on that very window (not on another of GpuVM's windows over it).
function Click-InWindow($Element, [IntPtr]$Window, [double]$Seconds = 4) {
    if (-not $Element) { return $false }
    $deadline = (Get-Date).AddSeconds($Seconds); $last = $null; $x = 0; $y = 0
    while ((Get-Date) -lt $deadline) {
        $r = try { $Element.Current.BoundingRectangle } catch { $null }
        if ($r -and $r.Width -gt 0 -and $r.Height -gt 0) {
            $x = [int]($r.X + $r.Width / 2); $y = [int]($r.Y + $r.Height / 2)
            $key = "$x,$y,$([int]$r.Width)"
            if ($key -eq $last -and [RealWin]::RootAt($x, $y) -eq $Window) { [RealWin]::Click($x, $y); return $true }
            $last = $key
        }
        Start-Sleep -Milliseconds 150
    }
    Write-Real "     click refused: $([RealWin]::Describe([RealWin]::RootAt($x, $y))) is over the target at $x,$y"
    $false
}

# The status notch over the picture: a status bar of class "sn" in a small window of GpuVM's.
function Get-Notch {
    foreach ($w in Get-AppWindows) {
        if ($w.W -ge 900) { continue }
        $root = Get-Element $w.Handle
        if (-not $root) { continue }
        $bar = try { $root.FindFirst([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::StatusBar)) } catch { $null }
        if (-not $bar -or $bar.Current.ClassName -notmatch '^sn\b') { continue }
        return [pscustomobject]@{ Text = (Get-Texts $bar); Root = $bar; Window = $w.Handle }
    }
    $null
}

function Wait-Notch([string]$Pattern, [double]$Seconds = 10) {
    $n = Wait-For { $x = Get-Notch; if ($x -and $x.Text -match $Pattern) { $x } } $Seconds
    if ($n) { $n } else { Get-Notch }
}

# The viewer's picture window (the largest window of a GpuVMViewer process).
function Get-Viewer {
    foreach ($p in @(Get-Process GpuVMViewer -ErrorAction SilentlyContinue)) {
        $best = $null
        foreach ($h in [RealWin]::WindowsOf([uint32]$p.Id)) {
            $r = [RealWin]::Rect($h)
            if ($r[2] -lt 200 -or $r[3] -lt 150) { continue }
            if (-not $best -or $r[2] * $r[3] -gt $best.W * $best.H) { $best = [pscustomobject]@{ Handle = $h; Pid = $p.Id; X = $r[0]; Y = $r[1]; W = $r[2]; H = $r[3] } }
        }
        if ($best) { return $best }
    }
    $null
}

# Whether the person sees the picture: the viewer's window is what sits at its own centre and at two more points.
function Test-PictureOnScreen {
    $v = Get-Viewer
    if (-not $v -or [RealWin]::IsIconic($v.Handle)) { return $false }
    foreach ($f in @(@(0.5, 0.5), @(0.25, 0.4), @(0.75, 0.6))) {
        if ([RealWin]::RootAt($v.X + [int]($v.W * $f[0]), $v.Y + [int]($v.H * $f[1])) -ne $v.Handle) { return $false }
    }
    $true
}

# The viewer window's own content (per-window capture) as { Dark, Colors, Spread, Bitmap }.
function Get-ViewerPicture {
    $v = Get-Viewer
    if (-not $v) { return $null }
    $b = [RealWin]::Capture($v.Handle)
    if (-not $b) { return $null }
    $s = [RealWin]::Picture($b)
    [pscustomobject]@{ Dark = $s[0]; Colors = [int]$s[1]; Spread = $s[2]; Bitmap = $b; W = $b.Width; H = $b.Height }
}

# A live machine's desktop: not mostly black, many colors, brightness that varies.
function Test-LivePicture($P) { $P -and $P.Dark -lt 0.9 -and $P.Colors -ge 24 -and $P.Spread -ge 12 }

# ---------- real input

# Waits for the person to leave mouse and keyboard alone for $QuietSeconds, up to $Seconds; $true once they did.
function Wait-PersonQuiet([double]$QuietSeconds = 5, [double]$Seconds = 60) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do { if ([RealWin]::IdleMs() -ge $QuietSeconds * 1000) { return $true }; Start-Sleep -Milliseconds 250 } while ((Get-Date) -lt $deadline)
    [RealWin]::IdleMs() -ge $QuietSeconds * 1000
}

# Ctrl+Alt+Shift+key to the viewer, only when it holds the keyboard.
function Send-ViewerCombo([char]$Key) {
    $v = Get-Viewer
    if (-not $v) { return 'no viewer' }
    if ([RealWin]::GetForegroundWindow() -ne $v.Handle) { return "the keyboard is with $([RealWin]::Foreground())" }
    [RealWin]::Combo([byte]$Key)
    $null
}

# ---------- an agent: an MCP session of GpuVM's own server

function Start-Mcp([string]$Exe, [string]$Name, [string]$Log) {
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe, '--mcp')
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.UseShellExecute = $false
    $psi.StandardOutputEncoding = [Text.UTF8Encoding]::new($false); $psi.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $p = [Diagnostics.Process]::new(); $p.StartInfo = $psi
    $writer = [IO.StreamWriter]::new([IO.FileStream]::new($Log, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite)); $writer.AutoFlush = $true
    $null = Register-ObjectEvent -InputObject $p -EventName ErrorDataReceived -MessageData $writer -Action { if ($null -ne $EventArgs.Data) { $Event.MessageData.WriteLine($EventArgs.Data) } }
    $null = $p.Start()
    $p.BeginErrorReadLine()
    $s = [pscustomobject]@{ Process = $p; Id = 0; Pending = $null; Stash = @{}; Writer = $writer }
    $null = Receive-Mcp $s (Send-Mcp $s 'initialize' @{ protocolVersion = '2025-06-18'; capabilities = @{}; clientInfo = @{ name = $Name; version = '1' } }) 30
    $null = Send-Mcp $s 'notifications/initialized' $null -Notify
    $s
}

function Send-Mcp($Session, [string]$Method, $Params, [switch]$Notify) {
    $msg = [ordered]@{ jsonrpc = '2.0'; method = $Method }
    if ($null -ne $Params) { $msg.params = $Params }
    if (-not $Notify) { $Session.Id++; $msg.id = $Session.Id }
    $Session.Process.StandardInput.WriteLine(($msg | ConvertTo-Json -Depth 10 -Compress)); $Session.Process.StandardInput.Flush()
    if (-not $Notify) { $Session.Id }
}

# The answer to call $Id, or $null when none came in $Seconds. Answers to other calls are kept for their own read.
function Receive-Mcp($Session, [int]$Id, [double]$Seconds) {
    if ($Session.Stash.ContainsKey($Id)) { $r = $Session.Stash[$Id]; $Session.Stash.Remove($Id); return $r }
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ($true) {
        if (-not $Session.Pending) { $Session.Pending = $Session.Process.StandardOutput.ReadLineAsync() }
        $left = [int][Math]::Max(0, ($deadline - (Get-Date)).TotalMilliseconds)
        if (-not $Session.Pending.Wait($left)) { return $null }
        $line = $Session.Pending.Result; $Session.Pending = $null
        if ($null -eq $line) { throw 'The MCP server closed.' }
        $r = $line | ConvertFrom-Json
        if ($r.id -eq $Id) { return $r }
        if ($null -ne $r.id) { $Session.Stash[[int]$r.id] = $r }
    }
}

function Start-Tool($Session, [string]$Name, [hashtable]$Arguments = @{}) { Send-Mcp $Session 'tools/call' @{ name = $Name; arguments = $Arguments } }

# A tool's answer: { Text, Error (the tool said it failed), Images, TimedOut }.
function Read-Tool($Session, [int]$Id, [double]$Seconds) {
    $r = Receive-Mcp $Session $Id $Seconds
    if ($null -eq $r) { return [pscustomobject]@{ Text = "(no answer in $Seconds s)"; Error = $true; Images = @(); TimedOut = $true } }
    if ($r.error) { return [pscustomobject]@{ Text = "JSON-RPC error: $($r.error.message)"; Error = $true; Images = @(); TimedOut = $false } }
    $content = @($r.result.content)
    [pscustomobject]@{
        Text = (($content | Where-Object type -eq 'text' | ForEach-Object text) -join ' ')
        Error = [bool]$r.result.isError
        Images = @($content | Where-Object type -eq 'image')
        TimedOut = $false
    }
}

function Invoke-Tool($Session, [string]$Name, [hashtable]$Arguments = @{}, [double]$Seconds = 120) { Read-Tool $Session (Start-Tool $Session $Name $Arguments) $Seconds }

function Stop-Mcp($Session) {
    if (-not $Session) { return }
    try { $Session.Process.StandardInput.Close(); if (-not $Session.Process.WaitForExit(8000)) { $Session.Process.Kill() } } catch { }
    try { $Session.Writer.Dispose() } catch { }
}

# ---------- the service's console (gpuvm call), as the app sends its commands

# -Raw: the console's JSON as it printed it.
function Invoke-GpuVMCli([string]$Command, [hashtable]$Arguments = @{}, [string]$Confirms = '', [switch]$Raw) {
    $cli = Join-Path $env:ProgramFiles 'GpuVM\gpuvm.com'
    $json = $Arguments | ConvertTo-Json -Compress -Depth 10
    $psi = [Diagnostics.ProcessStartInfo]::new($cli)
    foreach ($a in @('call', $Command, $json)) { $psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $proc = [Diagnostics.Process]::Start($psi)
    $out = $proc.StandardOutput.ReadToEndAsync(); $err = $proc.StandardError.ReadToEndAsync()
    $confirmed = $false
    $deadline = (Get-Date).AddMinutes(10)
    while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
        if ($Confirms -and -not $confirmed) { $confirmed = Confirm-GpuVMConsent $Confirms 1 } else { $null = $proc.WaitForExit(200) }
    }
    if (-not $proc.HasExited) { $proc.Kill($true); throw "$Command didn't finish in 10 minutes" }
    $proc.WaitForExit()
    $stderr = @($err.Result -split "`r?`n" | Where-Object { $_.Trim() })
    if ($proc.ExitCode) { throw "$Command failed: $(if ($stderr.Count) { $stderr[-1] } else { "exit $($proc.ExitCode)" })" }
    if ($Raw) { return $out.Result }
    if ($out.Result.Trim()) { $out.Result | ConvertFrom-Json }
}

# A deletion the service wants confirmed shows a Yes/No box of gpuvm.exe --consent naming what it deletes. It must name
# $Expect; then Yes is pressed with the dialog's own button message (no mouse: real input stays in the quiet blocks;
# .NET's UI Automation client has no Win32 button proxies, so it can't invoke them).
function Confirm-GpuVMConsent([string]$Expect, [double]$Seconds = 20) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'gpuvm.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match '--consent' })) {
            foreach ($h in [RealWin]::WindowsOf([uint32]$p.ProcessId)) {
                $box = Get-Element $h
                $yes = Get-AllUnder $box | Where-Object { try { $_.Current.ClassName -eq 'Button' -and $_.Current.Name -match '^\W*(Yes|S.)\W*$' } catch { $false } } | Select-Object -First 1
                if (-not $yes) { continue }
                $text = Get-Texts $box
                if ($text -notmatch [regex]::Escape($Expect)) {
                    Write-Real "     the confirmation doesn't name ${Expect}: $text"
                    $no = Get-AllUnder $box | Where-Object { try { $_.Current.ClassName -eq 'Button' -and $_.Current.Name -match '^\W*No\W*$' } catch { $false } } | Select-Object -First 1
                    if ($no) { $null = [RealWin]::PressDialogButton([IntPtr]$no.Current.NativeWindowHandle) }
                    return $false
                }
                if (-not [RealWin]::PressDialogButton([IntPtr]$yes.Current.NativeWindowHandle)) { return $false }
                return [bool](Wait-For { -not [RealWin]::IsWindowVisible($h) } 10)
            }
        }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $deadline)
    $false
}

function Get-MachinesRoot {
    $base = Get-Content -Raw -LiteralPath (Join-Path $env:ProgramFiles 'GpuVM\gpuvm\profiles\base.json') | ConvertFrom-Json
    $base.vm.root
}

# ---------- logs

# The lines a log got after byte $From.
function Read-LogFrom([string]$Path, [long]$From) {
    if (-not (Test-Path -LiteralPath $Path)) { return @() }
    $fs = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        if ($fs.Length -lt $From) { $From = 0 }
        $null = $fs.Seek($From, [IO.SeekOrigin]::Begin)
        $text = [IO.StreamReader]::new($fs, [Text.Encoding]::UTF8).ReadToEnd()
    } finally { $fs.Dispose() }
    @($text -split "`r?`n" | Where-Object { $_ })
}

function Get-LogSize([string]$Path) { if (Test-Path -LiteralPath $Path) { (Get-Item -LiteralPath $Path).Length } else { 0 } }

# An error line: app.log's " ERROR " (case-sensitive: WebView2's own "Error =" lines aren't GpuVM's), host.log's failed
# commands ("worker: <Command>: <why>"), and a panic in either.
function Test-ErrorLine([string]$Line) { $Line -cmatch ' ERROR ' -or $Line -match '^\d+ worker: [A-Z][a-z]+-GpuVM\w*: ' -or $Line -match 'panicked' }

# The app's identifier (its notification id and the folder of its WebView2 data), as the build sets it.
function Get-AppId { (Get-Content -Raw -LiteralPath (Join-Path (Get-RepoRoot) 'app\src-tauri\tauri.conf.json') | ConvertFrom-Json).identifier }

# ---------- toasts

# The text of GpuVM's notifications in Windows' notification history (Windows PowerShell reads WinRT): one string per
# notification, its tag first.
function Get-GpuVMToasts {
    $script = @'
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
foreach ($t in [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('APP_ID')) {
    $texts = @($t.Content.GetElementsByTagName('text') | ForEach-Object { $_.InnerText })
    "TOAST " + $t.Tag + " | " + ($texts -join ' | ')
}
'@
    $b64 = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script.Replace('APP_ID', (Get-AppId))))
    @(& "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -EncodedCommand $b64 2>$null |
        Where-Object { $_ -like 'TOAST *' } | ForEach-Object { $_.Substring(6) })
}

Export-ModuleMember -Function *
