# What another program can see of an OLE drag in progress: the foreground thread's GUI state (capture window, its
# class and process, flags) during a file drag from Explorer, a window moved by its title bar, and no drag at all.
# The file drag is cancelled with Esc before the button goes up, so nothing is moved or copied.
#   pwsh -NoProfile -File labs/085-wave1-live/drag-signal.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class DS {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct GUITHREADINFO { public int cbSize; public uint flags; public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret; public RECT rcCaret; }
  [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint tid, ref GUITHREADINFO g);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vk);
  [DllImport("user32.dll")] static extern IntPtr GetCursor();
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, IntPtr e);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool repaint);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public static void To(int x, int y) { SetCursorPos(x, y); mouse_event(1, 0, 0, 0, IntPtr.Zero); }
  public static void Down() { mouse_event(2, 0, 0, 0, IntPtr.Zero); }
  public static void Up() { mouse_event(4, 0, 0, 0, IntPtr.Zero); }
  public static void Esc() { keybd_event(0x1B, 1, 0, IntPtr.Zero); keybd_event(0x1B, 1, 2, IntPtr.Zero); }
  static string Cls(IntPtr h) { if (h == IntPtr.Zero) return "-"; var s = new StringBuilder(128); GetClassName(h, s, 128); return s.ToString(); }
  public static string Sample() {
    var g = new GUITHREADINFO(); g.cbSize = Marshal.SizeOf(g);
    bool ok = GetGUIThreadInfo(0, ref g);
    uint pid = 0; if (g.hwndCapture != IntPtr.Zero) GetWindowThreadProcessId(g.hwndCapture, out pid);
    string pname = "-"; try { if (pid != 0) pname = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { }
    return String.Format("ok={0} flags=0x{1:x} capture={2}/{3} movesize={4} lbutton={5} cursor=0x{6:x}", ok, g.flags, Cls(g.hwndCapture), pname, Cls(g.hwndMoveSize), (GetAsyncKeyState(1) & 0x8000) != 0, GetCursor().ToInt64());
  }
}
'@
$dir = Join-Path ([IO.Path]::GetTempPath()) 'lab085-drag'
$null = New-Item -ItemType Directory -Force $dir
$file = Join-Path $dir 'lab085-file.txt'
Set-Content $file 'lab085' -Encoding utf8
function Find-Explorer([string]$Name) {
    $cond = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty, 'CabinetWClass')
    foreach ($e in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $cond)) { if ($e.Current.Name -eq $Name) { return $e } }
}
Start-Process explorer.exe "/select,`"$file`""
$win = $null; for ($i = 0; $i -lt 40 -and -not $win; $i++) { Start-Sleep -Milliseconds 300; $win = Find-Explorer 'lab085-drag' }
if (-not $win) { throw 'Explorer did not open' }
$h = [IntPtr]$win.Current.NativeWindowHandle
try {
    [DS]::MoveWindow($h, 60, 120, 760, 520, $true) | Out-Null; [DS]::SetForegroundWindow($h) | Out-Null; Start-Sleep 1
    $item = $null
    for ($i = 0; $i -lt 20 -and -not $item; $i++) {
        $c = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::ListItem)
        $item = $win.FindAll([Windows.Automation.TreeScope]::Descendants, $c) | Where-Object { $_.Current.Name -like 'lab085-file*' } | Select-Object -First 1
        if (-not $item) { Start-Sleep -Milliseconds 300 }
    }
    if (-not $item) { throw 'file item not found' }
    $r = $item.Current.BoundingRectangle
    $sx = [int]($r.X + 30); $sy = [int]($r.Y + $r.Height / 2)
    "idle: $([DS]::Sample())"
    [DS]::To($sx, $sy); Start-Sleep -Milliseconds 150; [DS]::Down(); Start-Sleep -Milliseconds 150
    for ($i = 1; $i -le 20; $i++) { [DS]::To($sx + 15 * $i, $sy + 8 * $i); Start-Sleep -Milliseconds 40; if ($i % 4 -eq 0) { "file drag step ${i}: $([DS]::Sample())" } }
    [DS]::Esc(); Start-Sleep -Milliseconds 200
    "after Esc (button down): $([DS]::Sample())"
    [DS]::Up(); Start-Sleep -Milliseconds 300
    "after up: $([DS]::Sample())"
    # A window moved by its title bar.
    [DS]::To(400, 135); Start-Sleep -Milliseconds 150; [DS]::Down(); Start-Sleep -Milliseconds 150
    for ($i = 1; $i -le 8; $i++) { [DS]::To(400 + 10 * $i, 135 + 5 * $i); Start-Sleep -Milliseconds 40 }
    "window move: $([DS]::Sample())"
    [DS]::Up(); Start-Sleep -Milliseconds 300
    # A rubber-band selection in the empty part of the list.
    [DS]::To(700, 560); Start-Sleep -Milliseconds 150; [DS]::Down(); Start-Sleep -Milliseconds 150
    for ($i = 1; $i -le 8; $i++) { [DS]::To(700 - 20 * $i, 560 - 10 * $i); Start-Sleep -Milliseconds 40 }
    "rubber band: $([DS]::Sample())"
    [DS]::Up()
}
finally {
    [DS]::Up()
    try { $win.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() } catch { }
    Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
}
