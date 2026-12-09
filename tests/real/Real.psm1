#Requires -Version 7.3
# Helpers of the real layer: the installed app's identity, checks and their record, the app's windows (UI Automation
# and per-window capture), real input, an MCP session of GpuVM's own server, the service's console, and the PC's logs.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes, WindowsBase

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

  // Modifiers Windows holds down for every program; a release that never reached Windows leaves one there.
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vk);
  static readonly int[] HeldVk = { 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C };
  static readonly string[] HeldName = { "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin", "RWin" };
  public static string Held() { var l = new List<string>(); for (int i = 0; i < HeldVk.Length; i++) if ((GetAsyncKeyState(HeldVk[i]) & 0x8000) != 0) l.Add(HeldName[i]); return string.Join(",", l); }
  public static void ReleaseHeld() { foreach (var vk in HeldVk) if ((GetAsyncKeyState(vk) & 0x8000) != 0) Key((byte)vk, true); }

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

if (-not ('RealMore' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Threading.Thread, System.Diagnostics.Process, System.Collections, System.Runtime, System.Runtime.InteropServices, System.ComponentModel.Primitives, System.Linq, System.Private.Windows.GdiPlus, System.Private.Windows.Core @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Collections.Generic; using System.Drawing; using System.Drawing.Imaging;
public static class RealMore {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern short VkKeyScan(char c);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool r);
  [DllImport("user32.dll")] static extern bool GetClipCursor(out RECT r);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string name);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string name);
  [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuString(IntPtr m, uint item, StringBuilder s, int n, uint flags);
  [DllImport("user32.dll")] static extern bool GetMenuItemRect(IntPtr h, IntPtr m, uint item, out RECT r);
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref NII id, out RECT r);
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("gdi32.dll")] static extern uint GetPixel(IntPtr dc, int x, int y);
  [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GTI info);
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] struct GTI { public int cbSize, flags; public IntPtr active, focus, capture, menuOwner, moveSize, caret; public RECT rcCaret; }
  struct RECT { public int L, T, R, B; }
  struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct NII { public uint cbSize; public IntPtr hWnd; public uint uID; public Guid guidItem; }

  // ---- input
  public static void Move(int x, int y) { SetCursorPos(x, y); mouse_event(1, 0, 0, 0, IntPtr.Zero); }
  public static int[] Cursor() { POINT p; GetCursorPos(out p); return new[] { p.X, p.Y }; }
  public static void Down() { mouse_event(2, 0, 0, 0, IntPtr.Zero); }
  public static void Up() { mouse_event(4, 0, 0, 0, IntPtr.Zero); }
  public static void RightClick(int x, int y) { SetCursorPos(x - 30, y - 20); System.Threading.Thread.Sleep(80); for (int i = 1; i <= 6; i++) { SetCursorPos(x - 30 + 5 * i, y - 20 + (20 * i) / 6); System.Threading.Thread.Sleep(15); } System.Threading.Thread.Sleep(150); mouse_event(8,0,0,0,IntPtr.Zero); System.Threading.Thread.Sleep(40); mouse_event(16,0,0,0,IntPtr.Zero); }
  public static void Drag(int x1, int y1, int x2, int y2) {
    SetCursorPos(x1, y1); System.Threading.Thread.Sleep(120); mouse_event(2,0,0,0,IntPtr.Zero); System.Threading.Thread.Sleep(100);
    for (int i = 1; i <= 24; i++) { SetCursorPos(x1 + (x2 - x1) * i / 24, y1 + (y2 - y1) * i / 24); System.Threading.Thread.Sleep(20); }
    System.Threading.Thread.Sleep(150); mouse_event(4,0,0,0,IntPtr.Zero);
  }
  static void Key(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(35); }
  public static void Press(byte vk) { Key(vk, false); Key(vk, true); }
  public static void Type(string s) {
    foreach (char c in s) { short v = VkKeyScan(c); byte vk = (byte)(v & 0xFF); bool shift = ((v >> 8) & 1) != 0;
      if (shift) Key(0x10, false); Key(vk, false); Key(vk, true); if (shift) Key(0x10, true); }
  }

  // ---- windows
  // The window with the keyboard inside the thread of $Top: "itself", another window's class, or "none".
  public static string KeyboardIn(IntPtr top) {
    uint pid; uint thread = GetWindowThreadProcessId(top, out pid);
    var g = new GTI(); g.cbSize = Marshal.SizeOf(typeof(GTI));
    if (!GetGUIThreadInfo(thread, ref g)) return "unknown";
    if (g.focus == IntPtr.Zero) return "none";
    return g.focus == top ? "itself" : Cls(g.focus);
  }
  public static string Clip() { RECT r; GetClipCursor(out r); return r.L + "," + r.T + "," + r.R + "," + r.B; }
  static string Cls(IntPtr h) { var c = new StringBuilder(256); GetClassName(h, c, 256); return c.ToString(); }
  static uint Pid(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
  // Every window class of a process, its message-only windows included.
  public static string[] Classes(uint pid) {
    var list = new List<string>();
    EnumWindows((h, l) => { if (Pid(h) == pid) list.Add(Cls(h)); return true; }, IntPtr.Zero);
    IntPtr after = IntPtr.Zero;
    for (int i = 0; i < 4096; i++) { after = FindWindowEx(new IntPtr(-3), after, null, null); if (after == IntPtr.Zero) break; if (Pid(after) == pid) list.Add(Cls(after)); }
    return list.ToArray();
  }
  // Windows draws a caption on GpuVM's small windows as a white "GpuVM" title bar.
  public static int Captioned(uint pid) {
    int n = 0;
    EnumWindows((h, l) => { if (Pid(h) == pid && IsWindowVisible(h)) { RECT r; GetWindowRect(h, out r); long style = (long)GetWindowLongPtr(h, -16);
      int w = r.R - r.L; if (w < 900 && w > 20 && r.L > -20000 && r.T > -20000 && (style & 0xC00000) == 0xC00000) n++; } return true; }, IntPtr.Zero);
    return n;
  }
  public static IntPtr Find(string cls) { return FindWindow(cls, null); }
  // The open popup menu (#32768) and its items, "name|x|y|w|h", read through the menu itself.
  public static IntPtr Menu() {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { if (Cls(h) == "#32768" && IsWindowVisible(h)) { found = h; return false; } return true; }, IntPtr.Zero);
    return found;
  }
  public static string[] MenuItems(IntPtr menuWindow) {
    var list = new List<string>();
    IntPtr m = SendMessage(menuWindow, 0x01E1, IntPtr.Zero, IntPtr.Zero);
    if (m == IntPtr.Zero) return list.ToArray();
    int n = GetMenuItemCount(m);
    for (uint i = 0; i < n && i < 32; i++) {
      var sb = new StringBuilder(128); GetMenuString(m, i, sb, 128, 0x400);
      RECT r; if (!GetMenuItemRect(IntPtr.Zero, m, i, out r)) continue;
      list.Add(sb.ToString().Replace("&", "") + "|" + r.L + "|" + r.T + "|" + (r.R - r.L) + "|" + (r.B - r.T));
    }
    return list.ToArray();
  }
  // Where the shell shows a process's notification icon (by its hidden tray_icon_app window), or null.
  public static int[] TrayIcon(uint pid) {
    var wins = new List<IntPtr>();
    foreach (var parent in new[] { IntPtr.Zero, new IntPtr(-3) }) {
      IntPtr a = IntPtr.Zero;
      for (int i = 0; i < 4096; i++) { a = FindWindowEx(parent, a, "tray_icon_app", null); if (a == IntPtr.Zero) break; if (Pid(a) == pid) wins.Add(a); }
    }
    foreach (var h in wins) for (uint id = 0; id < 64; id++) {
      var n = new NII { cbSize = (uint)Marshal.SizeOf(typeof(NII)), hWnd = h, uID = id };
      RECT r; if (Shell_NotifyIconGetRect(ref n, out r) == 0 && r.R > r.L) return new[] { r.L, r.T, r.R - r.L, r.B - r.T };
    }
    return null;
  }
  public static bool Inside(IntPtr h, int x, int y) { if (h == IntPtr.Zero || !IsWindowVisible(h)) return false; RECT r; GetWindowRect(h, out r); return x >= r.L && x < r.R && y >= r.T && y < r.B; }
  public static IntPtr Chevron() { return FindWindowEx(FindWindowEx(FindWindow("Shell_TrayWnd", null), IntPtr.Zero, "TrayNotifyWnd", null), IntPtr.Zero, "Button", null); }

  // ---- pixels
  public static Bitmap Grab(int x, int y, int w, int h) { var b = new Bitmap(w, h, PixelFormat.Format32bppArgb); using (var g = Graphics.FromImage(b)) g.CopyFromScreen(x, y, 0, 0, new Size(w, h)); return b; }
  public static byte[] Bytes(Bitmap b) { var d = b.LockBits(new Rectangle(0, 0, b.Width, b.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb); var px = new byte[d.Stride * b.Height]; Marshal.Copy(d.Scan0, px, 0, px.Length); b.UnlockBits(d); return px; }
  public static int[] Pixel(int x, int y) { IntPtr dc = GetDC(IntPtr.Zero); uint p = GetPixel(dc, x, y); ReleaseDC(IntPtr.Zero, dc); return new[] { (int)(p & 0xFF), (int)((p >> 8) & 0xFF), (int)((p >> 16) & 0xFF) }; }
  // What Windows 10 shows where a transparent window should be see-through.
  public static bool Pale(int x, int y) { var c = Pixel(x, y); int mx = Math.Max(c[0], Math.Max(c[1], c[2])), mn = Math.Min(c[0], Math.Min(c[1], c[2])); return c[0] + c[1] + c[2] > 540 && mx - mn < 45; }
  // Share of dark and of light pixels in a region of a bitmap (the whole bitmap when the region is empty).
  public static double[] Tones(Bitmap b, int x, int y, int w, int h) {
    if (w <= 0 || h <= 0) { x = 0; y = 0; w = b.Width; h = b.Height; }
    var px = Bytes(b); int stride = b.Width * 4, dark = 0, light = 0, n = 0;
    for (int j = y; j < Math.Min(b.Height, y + h); j++) for (int i = x; i < Math.Min(b.Width, x + w); i += 2) { int k = j * stride + i * 4; int s = px[k] + px[k+1] + px[k+2]; if (s < 200) dark++; if (s > 600) light++; n++; }
    return n == 0 ? new double[] { 0, 0 } : new[] { (double)dark / n, (double)light / n };
  }
  // Share of a 30x30 grid of points in a region whose color differs clearly between two bitmaps of one size.
  public static double Changed(Bitmap a, Bitmap b, int x, int y, int w, int h) {
    int n = 0, c = 0; var pa = Bytes(a); var pb = Bytes(b); int stride = a.Width * 4;
    if (a.Width != b.Width || a.Height != b.Height) return -1;
    for (int i = 0; i < 30; i++) for (int j = 0; j < 30; j++) { int px = x + w * i / 30, py = y + h * j / 30; if (px >= a.Width || py >= a.Height) continue; int k = py * stride + px * 4; n++;
      if (Math.Abs(pa[k] - pb[k]) + Math.Abs(pa[k+1] - pb[k+1]) + Math.Abs(pa[k+2] - pb[k+2]) > 20) c++; }
    return n == 0 ? -1 : (double)c / n;
  }
  // Near-black pixels in a box of the screen: Windows' arrow cursor has a black edge; the agent's cursor has none.
  public static int Black(int x, int y, int w, int h) { IntPtr dc = GetDC(IntPtr.Zero); int n = 0; for (int j = 0; j < h; j++) for (int i = 0; i < w; i++) { uint p = GetPixel(dc, x + i, y + j); if ((p & 0xFF) + ((p >> 8) & 0xFF) + ((p >> 16) & 0xFF) < 90) n++; } ReleaseDC(IntPtr.Zero, dc); return n; }
  // Short-lived patches: 4x4 blocks where nearly every pixel is white (or black) in a frame but wasn't just before nor two frames later.
  public static int Flash(byte[] b, byte[] n, byte[] a, int stride, bool black) {
    int w = stride / 4, h = n.Length / stride, count = 0;
    for (int by = 0; by + 4 <= h; by += 4) for (int bx = 0; bx + 4 <= w; bx += 4) {
      int hit = 0;
      for (int y = by; y < by + 4; y++) for (int x = bx; x < bx + 4; x++) { int i = y * stride + x * 4; bool now = black ? K(n, i) : W(n, i); if (now && !(black ? K(b, i) : W(b, i)) && !(black ? K(a, i) : W(a, i))) hit++; }
      if (hit >= 14) count++;
    }
    return count;
  }
  static bool K(byte[] p, int i) { return p[i] + p[i+1] + p[i+2] < 45; }
  static bool W(byte[] p, int i) { int b = p[i], g = p[i+1], r = p[i+2]; int mx = Math.Max(r, Math.Max(g, b)), mn = Math.Min(r, Math.Min(g, b)); return r + g + b > 600 && mx - mn < 24; }
  static bool P(byte[] p, int i) { int b = p[i], g = p[i+1], r = p[i+2]; int mx = Math.Max(r, Math.Max(g, b)), mn = Math.Min(r, Math.Min(g, b)); return r + g + b > 540 && mx - mn < 45; }
  // Blocks with any pale pixel, grown by one block: what was already light at the start or the end.
  public static bool[] PaleMask(byte[] f, int stride) {
    int w = stride / 4, h = f.Length / stride, bw = w / 4, bh = h / 4; var m = new bool[bw * bh];
    for (int by = 0; by < bh; by++) for (int bx = 0; bx < bw; bx++) {
      bool any = false;
      for (int y = by * 4; y < by * 4 + 4 && !any; y++) for (int x = bx * 4; x < bx * 4 + 4; x++) if (P(f, y * stride + x * 4)) { any = true; break; }
      if (!any) continue;
      for (int dy = -1; dy <= 1; dy++) for (int dx = -1; dx <= 1; dx++) { int nx = bx + dx, ny = by + dy; if (nx >= 0 && ny >= 0 && nx < bw && ny < bh) m[ny * bw + nx] = true; }
    }
    return m;
  }
  // Pale patches that stay put for three frames where neither the first nor the last frame was light (a bar left on screen).
  public static int Lasting(bool[] first, byte[] a, byte[] b, byte[] c, bool[] last, int stride) {
    int w = stride / 4, h = a.Length / stride, bw = w / 4, count = 0;
    for (int by = 0; by + 4 <= h; by += 4) for (int bx = 0; bx + 4 <= w; bx += 4) {
      int k = (by / 4) * bw + bx / 4; if (first[k] || last[k]) continue;
      int hit = 0;
      for (int y = by; y < by + 4; y++) for (int x = bx; x < bx + 4; x++) { int i = y * stride + x * 4; bool still = Math.Abs(a[i] - c[i]) + Math.Abs(a[i+1] - c[i+1]) + Math.Abs(a[i+2] - c[i+2]) < 18; if (P(a, i) && P(b, i) && P(c, i) && still) hit++; }
      if (hit >= 14) count++;
    }
    return count;
  }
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

# What covers a point a click was refused at: the window, its place and kind, and the whole screen saved next to it.
$script:Refusals = 0
function Get-CoverAt([int]$X, [int]$Y) {
    $h = [RealWin]::RootAt($X, $Y)
    $script:Refusals++
    $screen = [Windows.Forms.SystemInformation]::VirtualScreen
    $b = [RealMore]::Grab($screen.X, $screen.Y, $screen.Width, $screen.Height)
    Save-Bitmap $b "click-refused-$($script:Refusals)"; $b.Dispose()
    "$([RealWin]::Describe($h)) at $([RealWin]::Rect($h) -join ',') ($(if ([RealWin]::Transparent($h)) { 'an overlay' } else { 'opaque' }), foreground: $([RealWin]::Foreground()); screen in click-refused-$($script:Refusals).png)"
}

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
    Write-Real "     click refused: $(Get-CoverAt $x $y) is over the target at $x,$y"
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
        $r = try { $bar.Current.BoundingRectangle } catch { [Windows.Rect]::Empty }
        if ($r.IsEmpty) { continue }
        return [pscustomobject]@{ Text = (Get-Texts $bar); Root = $bar; Window = $w.Handle; X = [int]$r.X; Y = [int]$r.Y; W = [int]$r.Width; H = [int]$r.Height }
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

# What covers the picture when it isn't on screen: the window at each point Test-PictureOnScreen reads, and the keyboard's.
function Get-PictureCover {
    $v = Get-Viewer
    if (-not $v) { return 'no viewer window' }
    $at = foreach ($f in @(@(0.5, 0.5), @(0.25, 0.4), @(0.75, 0.6))) {
        $x = $v.X + [int]($v.W * $f[0]); $y = $v.Y + [int]($v.H * $f[1])
        $h = [RealWin]::RootAt($x, $y)
        "$x,$y $(if ($h -eq $v.Handle) { 'picture' } else { [RealWin]::Describe($h) })"
    }
    "viewer $($v.X),$($v.Y) $($v.W)x$($v.H)$(if ([RealWin]::IsIconic($v.Handle)) { ' minimized' }); at $($at -join '; '); keyboard with $([RealWin]::Foreground())"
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
    # Recorded for R98, then let go so one stuck key doesn't turn every later key into a shortcut.
    $held = Wait-For { -not [RealWin]::Held() } 1 50
    if (-not $held) {
        $keys = [RealWin]::Held(); [RealWin]::ReleaseHeld()
        $still = Wait-For { -not [RealWin]::Held() } 1 50
        $script:HeldAfterCombo += "Ctrl+Alt+Shift+$Key left $keys held$(if (-not $still) { " (still held after the run let go of them: $([RealWin]::Held()))" })"
    }
    $null
}

$script:HeldAfterCombo = @()
function Get-HeldAfterCombo { $script:HeldAfterCombo }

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

# ---------- the main window's pages (UI Automation: setup and cleanup, never the input being tested)

function Get-MainElement { $app = Get-App; if ($app -and $app.Main -ne [IntPtr]::Zero) { Get-Element $app.Main } }

function Find-All($Root, [string]$Type = '', [string]$Pattern = '', [string]$Class = '') {
    if (-not $Root) { return @() }
    $cond = if ($Type) { [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::$Type) } else { [Windows.Automation.Condition]::TrueCondition }
    try { @($Root.FindAll([Windows.Automation.TreeScope]::Descendants, $cond) | Where-Object { try { $c = $_.Current; $c.Name -match $Pattern -and (-not $Class -or $c.ClassName -match $Class) } catch { $false } }) } catch { @() }
}

function Find-One($Root, [string]$Type = '', [string]$Pattern = '', [string]$Class = '') { Find-All $Root $Type $Pattern $Class | Select-Object -First 1 }

# Invoke, or select (radio buttons and tabs), or toggle: what UI Automation offers for the element.
function Use-Element($Element) {
    if (-not $Element) { return $false }
    $p = $null
    try {
        if ($Element.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
        if ($Element.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select(); return $true }
        if ($Element.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $p.Toggle(); return $true }
    } catch { Write-Real "     couldn't use '$(try { $Element.Current.Name } catch { '?' })': $($_.Exception.Message)" }
    $false
}

function Test-On($Element) {
    if (-not $Element) { return $false }
    try { if ($Element.Current.ClassName -match '\bon\b') { return $true } } catch { return $false }
    $p = $null
    try {
        if ($Element.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { return $p.Current.IsSelected }
        if ($Element.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { return $p.Current.ToggleState -eq 'On' }
    } catch { }
    $false
}

function Show-Main {
    $app = Get-App
    if (-not $app) { return $false }
    if (-not [RealWin]::IsWindowVisible($app.Main) -or [RealWin]::IsIconic($app.Main)) { $null = [RealMore]::ShowWindow($app.Main, 9) }
    [RealWin]::Front($app.Main)
}

# Home in the title bar while the picture shows in the window; the sidebar's pages are there again afterwards.
function Exit-Picture {
    $back = Find-One (Get-MainElement) '' '' '\btitlebar-back\b'
    if ($back) {
        $null = Wait-For { $b = Find-One (Get-MainElement) '' '' '\btitlebar-back\b'; -not $b -or $b.Current.IsEnabled } 15
        $null = Use-Element $back
        $null = Wait-For { -not (Find-One (Get-MainElement) '' '' '\btitlebar-back\b') } 10
    }
    $null = Wait-For { -not (Test-PictureOnScreen) } 8
}

function Get-Side([string]$Pattern) { Find-One (Get-MainElement) 'Button' $Pattern '\bside-item\b' }

function Open-Side([string]$Pattern) {
    Exit-Picture
    $side = Wait-For { Get-Side $Pattern } 8
    if (-not $side) { return $false }
    $null = Use-Element $side
    [bool](Wait-For { $s = Get-Side $Pattern; $s -and $s.Current.ClassName -match '\bactive\b' } 5)
}

function Open-Settings([string]$Tab) {
    if (-not (Open-Side '^(Settings|Ajustes)$')) { return $false }
    $t = Wait-For { Find-One (Get-MainElement) 'TabItem' $Tab '\bpref-nav-item\b' } 5
    if (-not $t) { return $false }
    if ($t.Current.ClassName -notmatch '\bon\b') { $null = Use-Element $t }
    [bool](Wait-For { $x = Find-One (Get-MainElement) 'TabItem' $Tab '\bpref-nav-item\b'; $x -and $x.Current.ClassName -match '\bon\b' } 4)
}

function Get-Radio([string]$Pattern) { Find-One (Get-MainElement) 'RadioButton' $Pattern }

# Which of the patterns names the selected radio button, or $null.
function Read-Radio([string[]]$Patterns) { foreach ($x in $Patterns) { if (Test-On (Get-Radio $x)) { return $x } }; $null }

function Select-Radio([string]$Pattern) {
    if (-not $Pattern) { return $false }
    $r = Wait-For { Get-Radio $Pattern } 4
    if (-not $r) { return $false }
    if (Test-On $r) { return $true }
    $null = Use-Element $r
    [bool](Wait-For { Test-On (Get-Radio $Pattern) } 4)
}

function Get-Label([string]$Pattern) { ($Pattern -replace '[\^\$\(\)]', '') -replace '\|', ' / ' }

# ---------- windows over the picture

# A window of GpuVM's (not its main one) whose texts match, with an enabled button matching $Button.
function Find-Dock([string]$Pattern, [string]$Button = '') {
    foreach ($w in Get-AppWindows) {
        $root = Get-Element $w.Handle
        if (-not $root -or (Get-Texts $root) -notmatch $Pattern) { continue }
        if (-not $Button) { return [pscustomobject]@{ Root = $root; Window = $w.Handle; Button = $null } }
        $b = Find-Named $root $Button ([Windows.Automation.ControlType]::Button)
        if ($b -and $b.Current.IsEnabled) { return [pscustomobject]@{ Root = $root; Window = $w.Handle; Button = $b } }
    }
    $null
}

# The viewer's side panel.
function Get-Panel {
    foreach ($w in Get-AppWindows) {
        if ($w.W -lt 250 -or $w.H -lt 300) { continue }
        $root = Get-Element $w.Handle
        if (Find-Named $root '^(Viewer panel|Panel del visor)$') { return [pscustomobject]@{ Handle = $w.Handle; X = $w.X; Y = $w.Y; W = $w.W; H = $w.H; Root = $root } }
    }
    $null
}

function Get-PanelWidget([string]$Pattern) {
    $p = Get-Panel
    if (-not $p) { return $null }
    Find-All $p.Root '' $Pattern '\bvp-widget\b' | Select-Object -First 1
}

function Show-Element($Element) { $p = $null; try { if ($Element.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern, [ref]$p)) { $p.ScrollIntoView(); Start-Sleep -Milliseconds 300 } } catch { } }

# Whether the viewer's picture covers its monitor.
function Test-FullScreen($V) {
    if (-not $V) { return $false }
    $b = [Windows.Forms.Screen]::FromHandle($V.Handle).Bounds
    $V.X -le $b.X -and $V.Y -le $b.Y -and $V.X + $V.W -ge $b.Right -and $V.Y + $V.H -ge $b.Bottom
}

# A person's click on the picture at a fraction of it, when the picture is what is there.
function Click-Picture([double]$FX, [double]$FY) {
    $v = Get-Viewer
    if (-not $v) { return $false }
    $x = $v.X + [int]($v.W * $FX); $y = $v.Y + [int]($v.H * $FY)
    if ([RealWin]::RootAt($x, $y) -ne $v.Handle) { Write-Real "     click refused: $(Get-CoverAt $x $y) is over the picture at $x,$y"; return $false }
    [RealWin]::Click($x, $y)
    $true
}

# The picture with the keyboard: a click on it when it hasn't, then the foreground is read.
$script:FocusPoint = @(0.35, 0.4)
function Set-FocusPoint([double]$X = 0.35, [double]$Y = 0.4) { $script:FocusPoint = @($X, $Y) }

function Focus-Picture {
    $v = Get-Viewer
    if (-not $v) { return $false }
    if ([RealWin]::GetForegroundWindow() -eq $v.Handle) { return $true }
    if (-not (Click-Picture $script:FocusPoint[0] $script:FocusPoint[1])) { return $false }
    [bool](Wait-For { $x = Get-Viewer; $x -and [RealWin]::GetForegroundWindow() -eq $x.Handle } 3)
}

# ---------- what is drawn on screen

function Get-ScreenBounds { [Windows.Forms.Screen]::PrimaryScreen.Bounds }

# A notch drawn on screen: mostly dark inside, and none of its corners pale (the box Windows paints around a
# transparent window that lost its surface). Measured twice: the window follows a size change a little after its content.
function Measure-Drawn($Notch, [string]$Name) {
    if (-not $Notch -or $Notch.W -lt 20 -or $Notch.H -lt 10) { return [pscustomobject]@{ Ok = $false; Detail = "$Name not on screen" } }
    $t = $null
    foreach ($wait in 400, 1100) {
        Start-Sleep -Milliseconds $wait
        $b = [RealMore]::Grab($Notch.X + 4, $Notch.Y + 4, $Notch.W - 8, $Notch.H - 8)
        $t = [RealMore]::Tones($b, 0, 0, 0, 0)
        Save-Bitmap $b ($Name -replace '\W', '-'); $b.Dispose()
        if ($t[0] -ge 0.45 -and $t[1] -le 0.25) { break }
    }
    $l = $Notch.X + 1; $tp = $Notch.Y + 1; $r = $Notch.X + $Notch.W - 2; $bt = $Notch.Y + $Notch.H - 2
    $pale = @(@(@($l, $tp), @($r, $tp), @($l, $bt), @($r, $bt)) | Where-Object { [RealMore]::Pale($_[0], $_[1]) }).Count
    [pscustomobject]@{ Ok = ($t[0] -ge 0.45 -and $t[1] -le 0.25 -and $pale -eq 0); Detail = ("{0}: dark {1:P0}, light {2:P0}, {3} of 4 corners pale" -f $Name, $t[0], $t[1], $pale) }
}

# Films the screen at half size while $Action runs: short-lived white or black patches and captioned GpuVM windows.
# -PictureChanges: the machine's own picture changes meanwhile, so only patches against the frames around them count.
# -Area: only that part of the screen is filmed (where the app draws what the action changes), not the machine's desktop.
function Measure-Flash([string]$Name, [scriptblock]$Action, [int]$Milliseconds = 2500, [switch]$PictureChanges, $Area) {
    $s = if ($Area) { [Drawing.Rectangle]::new($Area.X, $Area.Y, $Area.W, $Area.H) } else { Get-ScreenBounds }
    $half = { $f = [RealMore]::Grab($s.X, $s.Y, $s.Width, $s.Height); $x = [Drawing.Bitmap]::new($f, [int]($s.Width / 2), [int]($s.Height / 2)); $f.Dispose(); $x }
    $frames = [System.Collections.Generic.List[System.Drawing.Bitmap]]::new()
    $frames.Add((& $half))
    $app = Get-App
    $result = & $Action
    $sw = [Diagnostics.Stopwatch]::StartNew(); $captions = 0
    while ($sw.ElapsedMilliseconds -lt $Milliseconds) { $frames.Add((& $half)); if ($app) { $captions = [Math]::Max($captions, [RealMore]::Captioned([uint32]$app.Id)) } }
    $raw = @($frames | ForEach-Object { , ([RealMore]::Bytes($_)) })
    $stride = [int]($s.Width / 2) * 4
    $firstMask = [RealMore]::PaleMask($raw[0], $stride); $lastMask = [RealMore]::PaleMask($raw[$raw.Count - 1], $stride)
    $white = 0; $at = -1; $black = 0; $blackAt = -1
    for ($i = 1; $i -lt $frames.Count - 2; $i++) {
        $f = [RealMore]::Flash($raw[$i - 1], $raw[$i], $raw[$i + 2], $stride, $false)
        if (-not $PictureChanges) { $f = [Math]::Max($f, [RealMore]::Lasting($firstMask, $raw[$i], $raw[$i + 1], $raw[$i + 2], $lastMask, $stride)) }
        if ($f -gt $white) { $white = $f; $at = $i }
        $k = [RealMore]::Flash($raw[$i - 1], $raw[$i], $raw[$i + 2], $stride, $true)
        if ($k -gt $black) { $black = $k; $blackAt = $i }
    }
    $file = $Name -replace '\W', '-'
    if ($at -ge 0) { Save-Bitmap $frames[$at] "flash-$file-white" }
    # A failure keeps the frames around it too: what was drawn before and after tells a glitch from the picture changing.
    if ($at -ge 0 -and $white -ge 12) { Save-Bitmap $frames[$at - 1] "flash-$file-white-before"; Save-Bitmap $frames[$at + 2] "flash-$file-white-after" }
    if ($blackAt -ge 0) { Save-Bitmap $frames[$blackAt] "flash-$file-black" }
    $frames | ForEach-Object { $_.Dispose() }
    [pscustomobject]@{ Ok = ($white -lt 12 -and $black -lt 40 -and $captions -eq 0); Result = $result; Detail = "${Name}: $($raw.Count) frames, white patch $white blocks, black $black, captioned windows $captions" }
}

# ---------- the person's programs

# A program started as the person starts it (the Task Scheduler, outside this elevated shell); returns its new process.
function Start-AsPerson([string]$Exe, [string]$Arguments = '', [string]$Process = '') {
    $name = 'GpuVM-real-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $proc = if ($Process) { $Process } else { [IO.Path]::GetFileNameWithoutExtension($Exe) }
    $before = @(Get-Process $proc -ErrorAction SilentlyContinue | ForEach-Object Id)
    $action = if ($Arguments) { New-ScheduledTaskAction -Execute $Exe -Argument $Arguments } else { New-ScheduledTaskAction -Execute $Exe }
    Register-ScheduledTask -TaskName $name -Action $action -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries) | Out-Null
    try { Start-ScheduledTask -TaskName $name; Wait-For { Get-Process $proc -ErrorAction SilentlyContinue | Where-Object { $before -notcontains $_.Id } | Select-Object -First 1 } 20 }
    finally { Unregister-ScheduledTask -TaskName $name -Confirm:$false }
}

# Explorer windows on the desktop, by handle.
function Get-Explorers {
    $cond = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty, 'CabinetWClass')
    try { foreach ($e in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $cond)) { [pscustomobject]@{ Handle = [int64]$e.Current.NativeWindowHandle; Name = $e.Current.Name; Element = $e } } } catch { }
}

function Close-Explorer($Window) { if ($Window) { try { $Window.Element.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() } catch { } } }

# ---------- the tray

function Get-TrayIcon {
    foreach ($p in @(Get-Process gpuvm -ErrorAction SilentlyContinue)) {
        $r = [RealMore]::TrayIcon([uint32]$p.Id)
        if (-not $r) { continue }
        $cx = $r[0] + [int]($r[2] / 2); $cy = $r[1] + [int]($r[3] / 2)
        $area = if ([RealMore]::Inside([RealMore]::Find('NotifyIconOverflowWindow'), $cx, $cy)) { 'hidden icons' } elseif ([RealMore]::Inside([RealMore]::Find('Shell_TrayWnd'), $cx, $cy)) { 'next to the clock' } else { '' }
        return [pscustomobject]@{ X = $cx; Y = $cy; Area = $area }
    }
    $null
}

function Get-TrayMenu {
    $h = [RealMore]::Menu()
    if ($h -eq [IntPtr]::Zero) { return $null }
    $items = @([RealMore]::MenuItems($h) | Where-Object { $_ } | ForEach-Object { $f = $_ -split '\|'; [pscustomobject]@{ Name = $f[0]; X = [int]$f[1] + [int]([int]$f[3] / 2); Y = [int]$f[2] + [int]([int]$f[4] / 2) } })
    if ($items.Count) { [pscustomobject]@{ Items = $items; Names = @($items | ForEach-Object Name) } }
}

Export-ModuleMember -Function *
