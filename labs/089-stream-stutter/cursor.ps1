# Lab 089: the mouse held for games, then Ctrl+Alt+Shift+C (or -Key Z): is the PC's pointer still clipped
# (GetClipCursor smaller than the screen) and can it leave the viewer? Clicks the picture's centre first.
param([char]$Key = 'C', [switch]$Restore)
if (-not ('Lab089Cur' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Lab089Cur {
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool GetClipCursor(out RECT r);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, IntPtr e);
  static void K(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(40); }
  public static void Combo(byte key) { K(0x11, false); K(0x12, false); K(0x10, false); K(key, false); K(key, true); K(0x10, true); K(0x12, true); K(0x11, true); }
  public static void Click() { mouse_event(2, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(50); mouse_event(4, 0, 0, 0, IntPtr.Zero); }
  public static void Move(int dx, int dy) { mouse_event(1, dx, dy, 0, IntPtr.Zero); }
}
'@
}
function Clip { $r = New-Object Lab089Cur+RECT; [void][Lab089Cur]::GetClipCursor([ref]$r); "{0},{1}-{2},{3}" -f $r.L, $r.T, $r.R, $r.B }
function Pos { $p = New-Object Lab089Cur+POINT; [void][Lab089Cur]::GetCursorPos([ref]$p); "{0},{1}" -f $p.X, $p.Y }
[void][Lab089Cur]::SetCursorPos(960, 540); Start-Sleep -Milliseconds 300
[Lab089Cur]::Click(); Start-Sleep -Milliseconds 800
if ($Restore) { "back on the picture: clip=$(Clip)"; return }
"held:     clip=$(Clip) pos=$(Pos)"
[Lab089Cur]::Combo([byte][char]$Key); Start-Sleep -Milliseconds 800
"after $Key`: clip=$(Clip) pos=$(Pos)"
for ($i = 0; $i -lt 40; $i++) { [Lab089Cur]::Move(-60, 0); Start-Sleep -Milliseconds 15 }
"moved left: pos=$(Pos)"
