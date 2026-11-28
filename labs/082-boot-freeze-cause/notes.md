# Lab 082: why one start in three froze after a power-off

Question: lab 081 found that after power-offs that pull the plug, every third start "froze" a few seconds into
Windows (processors flat, agent gone, no events) and worked around it by restarting such a start. What is the cause?

Tools (run elevated, GpuVM's service running, on a copy of `agent-tpl` without GPU):
- `run.py <machine> <boots> hard|clean [--no-agent] [--keep-frozen]`: power-off, start, then per second the
  processors' runtime and the agent's `sys.info`; `good`, `frozen` (under 0.02 s of processor time in 10 s) or
  `other`. Timelines in `out/*.jsonl`.
- `inspect.py save <system-id> <file.vmrs>` pauses a running machine and saves its state; `inspect.py read <file>`
  prints each virtual processor's registers and stack (Windows SDK `vmsavedstatedumpprovider.dll`, no symbols).
- `memscan.py <file.vmrs> <text>...` counts ASCII/UTF-16 strings in the saved guest memory.
- `guest-reg.ps1` and `guest-bcd.ps1` read or change a stopped machine's registry or boot configuration (BCD).

## Findings (2026-11-28, Windows 10 Pro 19045 host and guest)

- **The frozen start is Windows RE, not Windows.** A frozen start saved with `inspect.py`: all 4 processors at the
  same kernel address, interrupts off, IRQL 0, `rcx = 0x400000F0` (Hyper-V's guest-idle register): every processor
  idle, nothing to do. Its memory holds the kernel options `MININT NOVGA RDIMAGEOFFSET=8192 ...` (a RAM-disk boot),
  1,897 `X:\Windows` paths, and a log line naming `C:\Recovery\WindowsRE\Winre.wim` written 3 s after that start
  began. Windows RE waits at its Automatic Repair screen for a person; a GpuVM machine shows nobody that screen.
- **Why every third start:** Windows' boot manager starts automatic repair after two unexpected shutdowns that come
  soon after boot. A hard power-off 30-50 s after each start is exactly that: start 3 goes to Windows RE, which
  resets the count, so 6, 9... follow. The guest's boot entry had `recoveryenabled Yes` and the default
  `bootstatuspolicy` (this is how Windows sets itself up). It lives on the guest's disk, so the count carried across
  runs, and a clean shutdown between starts never counts.
- **Ruled out:** the machine's state files (a fresh `vm.vmgs` and `vm.vmrs` before every start: still 3 of 8 starts
  frozen, at the same period) and GpuVM's agent (service disabled: 2 of 9 starts went to Windows RE; 2 more sat at
  ~0.01 s/s of processor time from power-on, most likely the boot manager's failure screen, not looked into).
- **Fix measured (lab copy, boot entry changed offline with bcdedit):** `recoveryenabled No` and
  `bootstatuspolicy IgnoreAllFailures` on the default entry: 11 of 12 hard cycles good. The 12th was a slow boot on
  a busy host (still climbing 0.02-0.5 s/s at 35 s, not Windows RE's burst and flat line); the classifier then
  called "frozen" anything under 0.1 s in 6 s and was tightened to 0.02 s in 10 s.
- Lab 081 had tried the same two settings from inside the guest without effect. Not verified why; a hard power-off
  soon after `bcdedit` can lose the change (the boot store is a registry hive written lazily), so here it is written
  offline.

## Product

`machine::boot_without_repair` (Rust, `offline::boot_without_repair`) sets both settings in the machine's BCD on its
EFI partition with GpuVM's own hive editor (never the host's registry), while the machine is off: when its agent is
installed, at the first start of a machine not checked yet (`repairOff` in its record), and after every power-off
that cut a running Windows (so an update that turned repair back on can't reach the second unexpected shutdown; if
that check fails, the next start does it). bcdedit reads the store it writes (`boot_store_loses_automatic_repair`,
ignored test, needs elevation). Lab 081's watchdog is gone.

Measured with the final build (`check_cost.py`, `run.py`, a new copy of `agent-tpl`, which got the settings when its
agent was installed):
- **15 of 15 hard cycles good** (plus 18 of 18 with the first version, which checked at the start): before, 1 in 3.
- **Start: median 0.8 s, p90 1.8 s**, one 7.1 s on a busy host (slow starts of 9-17 s also happened before the change,
  in the agent-off arm, with other sessions' machines running). The agent answered at a median 4.8 s. With lab 081's
  watchdog a good start returned only after the agent stayed connected 5 s (~10 s); a Windows RE start cost 23-45 s.
- The check itself, right after a hard power-off: median 650 ms, max 701 ms (12 rounds); now paid by the power-off,
  not the start (a start without it: median 0.83 s).
