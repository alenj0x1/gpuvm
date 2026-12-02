# Lab 089: every -Every seconds, the PC's GPU (clocks, use, encoder/decoder, power state), its foreground window, the
# viewer's window state, and every new 15 s line of the machine's WGC helper, into -Out (one line each).
param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Out, [int]$Every = 3, [int]$Minutes = 60)
if (-not ('Lab089Fg' -as [type])) {
    Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class Lab089Fg {
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  public struct RECT { public int L, T, R, B; }
  public static string Info() {
    var h = GetForegroundWindow(); var s = new StringBuilder(200); GetWindowText(h, s, 200);
    uint pid; GetWindowThreadProcessId(h, out pid); RECT r; GetWindowRect(h, out r);
    string name = ""; try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {}
    return name + " '" + s + "' " + (r.R - r.L) + "x" + (r.B - r.T);
  }
}
'@
}
$stats = Join-Path $PSScriptRoot 'stats.ps1'
$end = (Get-Date).AddMinutes($Minutes)
$since = Get-Date
$seen = @{}
$next = Get-Date
while ((Get-Date) -lt $end) {
    $g = (nvidia-smi --query-gpu=clocks.gr,utilization.gpu,utilization.encoder,utilization.decoder,pstate,temperature.gpu --format=csv,noheader,nounits) -replace ' ', ''
    "{0:HH:mm:ss} host clk,gpu,enc,dec,p,temp={1} fg={2}" -f (Get-Date), $g, [Lab089Fg]::Info() | Add-Content $Out
    if ((Get-Date) -ge $next) {
        $next = (Get-Date).AddSeconds(15)
        foreach ($l in (& pwsh -File $stats -Name $Name -Since $since.AddSeconds(-20))) {
            if ($l -notmatch '^\d' -or $seen.ContainsKey($l)) { continue }
            $seen[$l] = 1
            "           guest $l" | Add-Content $Out
        }
    }
    Start-Sleep -Seconds $Every
}
