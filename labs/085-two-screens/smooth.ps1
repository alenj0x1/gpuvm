#Requires -Version 7.3
<#
.SYNOPSIS
Lab 085: how smoothly the machine's pointer follows the PC's. Moves the PC pointer at a steady speed across the
picture on one monitor while grabbing a thin strip of that monitor every few ms, finds the machine's pointer drawn in
the stream, and reports its stalls (time it stays still while the PC pointer moves) and how far it trails.
The machine must already be open on screen. Nobody should touch the mouse while it runs.
.EXAMPLE
pwsh -File labs/085-two-screens/smooth.ps1 -X 0 -Width 1920 -Label main
#>
param([int]$X = 0, [int]$Width = 1920, [int]$Y = 540, [int]$Sweeps = 4, [string]$Label = 'run')
$ErrorActionPreference = 'Stop'
if (-not ('Smooth085' -as [type])) {
    Add-Type @'
using System; using System.Collections.Generic; using System.Diagnostics;
using System.Runtime.InteropServices;
public static class Smooth085 {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint p);
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr dc);
  [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleBitmap(IntPtr dc, int w, int h);
  [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr dc, IntPtr o);
  [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr d, int x, int y, int w, int h, IntPtr s, int sx, int sy, uint op);
  [DllImport("gdi32.dll")] static extern int GetDIBits(IntPtr dc, IntPtr bmp, uint start, uint lines, byte[] bits, byte[] info, uint usage);
  [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr o);
  [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr dc);
  static byte[] Strip(int x, int y, int w, int h) {
    IntPtr screen = GetDC(IntPtr.Zero), mem = CreateCompatibleDC(screen), bmp = CreateCompatibleBitmap(screen, w, h);
    IntPtr old = SelectObject(mem, bmp);
    BitBlt(mem, 0, 0, w, h, screen, x, y, 0x00CC0020);
    SelectObject(mem, old);
    var info = new byte[40];
    BitConverter.GetBytes(40).CopyTo(info, 0); BitConverter.GetBytes(w).CopyTo(info, 4); BitConverter.GetBytes(-h).CopyTo(info, 8);
    BitConverter.GetBytes((short)1).CopyTo(info, 12); BitConverter.GetBytes((short)32).CopyTo(info, 14);
    var bytes = new byte[w * h * 4];
    GetDIBits(mem, bmp, 0, (uint)h, bytes, info, 0);
    DeleteObject(bmp); DeleteDC(mem); ReleaseDC(IntPtr.Zero, screen);
    return bytes;
  }
  // Columns where the strip differs from the reference (no pointer in it): the pointer's left edge.
  static int Find(byte[] s, byte[] r, int w, int h) {
    for (int c = 0; c < w; c++) {
      int hits = 0;
      for (int row = 0; row < h; row++) { int i = (row * w + c) * 4; if (Math.Abs(s[i] - r[i]) + Math.Abs(s[i + 1] - r[i + 1]) + Math.Abs(s[i + 2] - r[i + 2]) > 90) hits++; }
      if (hits >= 2) return c;
    }
    return -1;
  }
  // One sweep: the PC pointer moves left to right over `ms`; returns rows of t, pc x, machine x (strip-relative).
  public static List<double[]> Sweep(int x0, int w, int y, int ms) {
    timeBeginPeriod(1);
    int h = 24, sy = y + 6;
    SetCursorPos(x0 + 20, y + 200); System.Threading.Thread.Sleep(400);
    var refStrip = Strip(x0, sy, w, h);
    var rows = new List<double[]>();
    var sw = Stopwatch.StartNew();
    int from = x0 + 60, to = x0 + w - 120;
    while (sw.ElapsedMilliseconds < ms) {
      double t = sw.Elapsed.TotalMilliseconds;
      int px = from + (int)((to - from) * t / ms);
      SetCursorPos(px, y);
      var s = Strip(x0, sy, w, h);
      int gx = Find(s, refStrip, w, h);
      rows.Add(new double[] { sw.Elapsed.TotalMilliseconds, px - x0, gx });
    }
    return rows;
  }
}
'@
}
$all = @()
for ($i = 0; $i -lt $Sweeps; $i++) { $all += , [Smooth085]::Sweep($X, $Width, $Y, 2500); Start-Sleep -Milliseconds 300 }
$stalls = @(); $lags = @(); $grabs = @(); $seen = 0; $total = 0
foreach ($rows in $all) {
    $prev = $null; $stillSince = $null
    for ($k = 1; $k -lt $rows.Count; $k++) { $grabs += $rows[$k][0] - $rows[$k - 1][0] }
    foreach ($r in $rows) {
        $total++
        if ($r[2] -lt 0) { continue }
        $seen++
        $lags += [Math]::Max(0, $r[1] - $r[2])
        if ($prev -ne $null -and [Math]::Abs($r[2] - $prev[2]) -le 1) { if (-not $stillSince) { $stillSince = $prev[0] } ; $stalls += $r[0] - $stillSince } else { $stillSince = $null }
        $prev = $r
    }
}
function Pct($a, $p) { if (-not $a.Count) { return 0 }; $s = $a | Sort-Object; $s[[Math]::Min($s.Count - 1, [int]($s.Count * $p))] }
$speed = ($Width - 180) / 2.5
"{0}: pointer found in {1}/{2} grabs (every {3:N1} ms), stall p95 {4:N0} ms, longest {5:N0} ms, trail p50 {6:N0} px ({7:N0} ms), p95 {8:N0} px ({9:N0} ms)" -f $Label, $seen, $total, (Pct $grabs 0.5), (Pct $stalls 0.95), (($stalls | Measure-Object -Maximum).Maximum), (Pct $lags 0.5), ((Pct $lags 0.5) / $speed * 1000), (Pct $lags 0.95), ((Pct $lags 0.95) / $speed * 1000)
