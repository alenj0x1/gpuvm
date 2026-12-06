# Checks in seconds what a long e2e run needs from this PC, before it starts: a run that would fail for the PC's sake
# (no machines on, room for disposables, memory, the service, no test machines left over) stops here instead.
param(
    [string]$Root = 'C:\GpuVM',
    # Machines of the person's that may stay (off) in the root.
    [string[]]$Keep = @('win-gpu'),
    # Room a disposable needs past the margin GpuVM keeps (create.rs DISPOSABLE_RESERVE_GB + machines.rs MARGIN_GB).
    [double]$DiskGB = 40,
    [double]$MemoryGB = 6
)
$ErrorActionPreference = 'Stop'
$fail = [Collections.Generic.List[string]]::new()

$running = @(hcsdiag list 2>$null | Where-Object { $_ -match '\S' })
if ($running.Count) { $fail.Add("machines are on (HCS): $($running -join '; ')") }
$on = @(Get-VM -ErrorAction SilentlyContinue | Where-Object State -ne 'Off')
if ($on.Count) { $fail.Add("Hyper-V machines are on: $(($on | ForEach-Object Name) -join ', ')") }

$machines = @(Get-ChildItem $Root -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike '.*' })
$extra = @($machines | Where-Object { $Keep -notcontains $_.Name })
if ($extra.Count) { $fail.Add("machines left over from earlier runs: $(($extra | ForEach-Object Name) -join ', ')") }

# What GpuVM sets aside for the machines' disks to grow: each machine's newest disk, up to its size.
$promised = 0.0
foreach ($m in $machines) {
    $disk = Get-ChildItem $m.FullName -Filter *.vhdx -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($disk) { try { $v = Get-VHD $disk.FullName; $promised += [math]::Max([double]0, [double]($v.Size - $v.FileSize)) / 1GB } catch { $fail.Add("couldn't read the disk of $($m.Name): $_") } }
}
$free = (Get-PSDrive ($Root.Substring(0, 1))).Free / 1GB
$room = $free - $promised
if ($room -lt $DiskGB) { $fail.Add(("disk: {0:N0} GB free, {1:N0} GB set aside for the machines' disks, {2:N0} GB left; a disposable needs {3:N0}" -f $free, $promised, $room, $DiskGB)) }

$mem = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB
if ($mem -lt $MemoryGB) { $fail.Add(("memory: {0:N1} GB free, the run needs {1:N0}" -f $mem, $MemoryGB)) }

$svc = Get-Service GpuVM -ErrorAction SilentlyContinue
if (-not $svc -or $svc.Status -ne 'Running') { $fail.Add("the GpuVM service isn't running ($($svc.Status))") }

if ($fail.Count) {
    $fail | ForEach-Object { "PREFLIGHT  $_" }
    exit 1
}
"PREFLIGHT  ok: disk {0:N0} GB left past the machines' growth, memory {1:N1} GB free, no machines on" -f $room, $mem
