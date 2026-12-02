# Lab 089: with the viewer full screen in front, presses a capture shortcut (-Key P: screenshot, R: record for
# -Seconds) and reports the new file in Pictures\GpuVM\<vm> or Videos\GpuVM\<vm> (codec, size, frame rate, length) and
# the viewer process's CPU while recording. -Keep leaves the file (deleted by default).
param([Parameter(Mandatory)][string]$Vm, [ValidateSet('P', 'R', 'B')][string]$Key = 'R', [int]$Seconds = 15, [switch]$Keep, [int]$WaitSave = 120)
if (-not ('Lab089Rec' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Lab089Rec {
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, IntPtr e);
  static void K(byte vk, bool up) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), up ? 2u : 0u, IntPtr.Zero); System.Threading.Thread.Sleep(40); }
  public static void Combo(byte key) { K(0x11, false); K(0x12, false); K(0x10, false); K(key, false); K(key, true); K(0x10, true); K(0x12, true); K(0x11, true); }
  public static void Click(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(100); mouse_event(2, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(50); mouse_event(4, 0, 0, 0, IntPtr.Zero); }
}
'@
}
$dir = if ($Key -eq 'P') { Join-Path ([Environment]::GetFolderPath('MyPictures')) "GpuVM\$Vm" } else { Join-Path ([Environment]::GetFolderPath('MyVideos')) "GpuVM\$Vm" }
$before = @(Get-ChildItem $dir -File -ErrorAction SilentlyContinue | ForEach-Object FullName)
[Lab089Rec]::Click(1500, 300); Start-Sleep -Milliseconds 600
[Lab089Rec]::Combo([byte][char]$Key)
$viewer = Get-Process GpuVMViewer | Select-Object -First 1
if ($Key -eq 'R') {
    $cpu0 = $viewer.TotalProcessorTime; $t0 = Get-Date
    Start-Sleep -Seconds $Seconds
    $viewer.Refresh()
    "viewer CPU while recording: {0:N2} cores" -f (($viewer.TotalProcessorTime - $cpu0).TotalSeconds / ((Get-Date) - $t0).TotalSeconds)
    [Lab089Rec]::Click(1500, 300); Start-Sleep -Milliseconds 400
    [Lab089Rec]::Combo([byte][char]'R')
}
$sw = [Diagnostics.Stopwatch]::StartNew()
$file = $null
while ($sw.Elapsed.TotalSeconds -lt $WaitSave -and -not $file) {
    Start-Sleep -Milliseconds 500
    $file = Get-ChildItem $dir -File -ErrorAction SilentlyContinue | Where-Object { $before -notcontains $_.FullName -and $_.Length -gt 0 } | Select-Object -First 1
}
if (-not $file) { "no new file in $dir after $WaitSave s"; return }
"saved {0:N1} s after stopping: {1} ({2:N1} MB)" -f $sw.Elapsed.TotalSeconds, $file.Name, ($file.Length / 1MB)
if ($Key -ne 'P') {
    ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,profile,pix_fmt,width,height,avg_frame_rate,nb_frames:format=duration -of default=nw=1 $file.FullName
}
$file.FullName
if (-not $Keep) { Remove-Item -LiteralPath $file.FullName -Force }
