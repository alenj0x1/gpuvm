# Lab 089: the system timer resolution (100 ns units) of this Windows: min/max allowed and current.
if (-not ('Lab089Timer' -as [type])) {
    Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Lab089Timer {
  [DllImport("ntdll.dll")] public static extern int NtQueryTimerResolution(out uint min, out uint max, out uint cur);
}
'@
}
$min = 0; $max = 0; $cur = 0
[void][Lab089Timer]::NtQueryTimerResolution([ref]$min, [ref]$max, [ref]$cur)
"timer coarsest=$($min/10000)ms finest=$($max/10000)ms current=$($cur/10000)ms"
