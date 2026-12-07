# Real layer (layer 4)

A short run against the installed GpuVM and real Hyper-V machines. It checks only what the three fast layers
(`app/tests/ui`, the service on a fake Hyper-V, the app crate's MCP contract) can't simulate: a real guest, a real GPU
partition, the viewer's picture and sandbox, the person's real mouse and keyboard, Windows' own notification and
administrator prompt, a real disk going back to a restore point, and the network a machine really gets.

```
pwsh -File tests/real/install.ps1        # build HEAD gently and install it (records which commit is installed)
pwsh -File tests/real/run.ps1            # one run
pwsh -File tests/real/run.ps1 -Repeat 10 # the confidence check: ten runs in a row
```

Both need an elevated shell. A run with no FAIL, no NOTRUN and no flaky check, on a clean checkout whose app is the
installed build, records layer `real` for HEAD in `tests/.layers-pass.json` (the record `tests/layers.py` keeps for
the other layers, which `scripts/release.py` reads).

## What the PC needs

- GpuVM installed from this checkout by `install.ps1` (the run refuses to record otherwise), its service running.
- The `agent-tpl` template, current (no failed or running update).
- About 4.6 GB of free memory (a 4 GB machine and GpuVM's margin) and 15 GB of disk GpuVM can give machines.
- No machine of the person's on. The run never starts, stops, changes or deletes them; it stops in its preflight
  instead. It deletes only its own machines (`e2e-gpu-xxxxxx`, `e2e-rp-xxxxxx`) and disposables earlier test runs left
  that no agent is using.
- Nobody using the mouse or keyboard during two short moments (a few seconds each). Before each, the run waits up
  to a minute for five quiet seconds; if they never come, those checks are NOTRUN and the layer isn't recorded.

## How a run goes

One disposable machine with the PC's GPU (`e2e-gpu-…`) serves every check up to R22, then is destroyed. A
disposable can't have restore points (turning it off deletes it), so a second, small machine (`e2e-rp-…`) is created,
kept as a normal machine, and deleted with its disk at the end. Everything the run makes is removed in its own
`finally`, and again by the next run's preflight if a run was killed.

Every check has a fixed id. A run that stops early records each id it didn't reach as FAIL. Each run writes its
evidence (screenshots, the guest's GPU probe, the service's answers, the MCP session's log, the app's log lines) to a
folder under `%TEMP%\gpuvm-real-<time>\run-NN`.

| Id | Check | Why it needs real hardware |
|---|---|---|
| R01 | The installed GpuVM is HEAD's build | Compares the installed programs with the build `install.ps1` recorded, and that build's sources with HEAD's |
| R02 | The running service and app are the installed programs, started after the install | Only the real Windows service and process show which binary runs |
| R03 | `create_disposable` with the GPU gives a machine whose agent answers | A real copy of the template boots and its guest agent connects |
| R04 | `run` works as the standard user `agent` (not an administrator, exit code reported) | The guest's real account and token |
| R05 | `screenshot` shows the machine's desktop, not a black frame | The guest's real capture path |
| R06 | The machine sees the PC's GPU as a working display adapter | GPU partitioning: DXGI and Device Manager inside the guest |
| R07 | Direct3D 11 runs on that GPU: a texture cleared on it reads back its color | Only the real GPU does the work |
| R08 | The service's read answers have the shape of the UI fake's (`mock-drift.mjs`) | Catches the fake drifting from the service the UI tests stand in for |
| R09–R13 | The machine reaches the internet, but not this PC, the router or the public address; nothing arrives at a listener on this PC | The real virtual switch, relay and firewall |
| R14 | `open_viewer`: the person sees a live picture (the viewer is on top, and its own window capture has a desktop in it) | The real stream, decoder and window |
| R15 | The viewer runs in its machine's own AppContainer at Low integrity | The real process token |
| R16 | A real click on the picture takes control: the notch says so and `list_machines` says paused | Real input through the viewer to the app |
| R17 | Ctrl+Alt+Shift+A gives the machine back: `wait_for_person` says handed back, no longer paused | Real keys read by the viewer |
| R18 | Ctrl+Alt+Shift+H hides the picture | Real keys and real windows |
| R19–R20 | A request while the picture is hidden shows a Windows notification whose text names the request and the machine (read from Windows' notification history), and it goes when the request ends | Windows' own notifications |
| R21 | An administrator prompt in the machine shows GpuVM's card; a real click on Deny answers it, and no consent.exe is left in the machine | The guest's secure desktop, read by the guest agent |
| R22 | `open_viewer` brings the picture back | The real viewer coming back after Home |
| R23 | `destroy` removes the disposable, its folder and its disk | Real files and Hyper-V |
| R24 | `restore_point_create` saves a point of a kept machine | Real differencing disks; the machine restarts |
| R25 | `restore_point_revert`, allowed on the dock, takes the disk back: the later file is gone, the earlier one is there | The real disk revert (the old suite never ran it: its machine was always disposable) |
| R26 | The kept machine is deleted with its disk | Real files, the console's confirmation |
| R27 | Nothing the run made is left: machines, folders, viewers, the MCP server, the firewall rule | The PC itself |
| R28–R29 | `host.log` and `app.log` got no unexpected error during the run | The installed app's own logs, which catch errors no check asked about |

Real input is limited to R16–R18 and R21. Everything else that needs the app's buttons never moves the person's
mouse: the dock's Allow for the revert goes through UI Automation, and the console's delete confirmation (a Win32
dialog that .NET's UI Automation can't invoke) gets its Yes through the dialog's own button message.

## How long it takes

Measured on an RTX 4060 PC: the first run after a while takes 11–13 minutes, the next ones about 6 minutes each
(`-Repeat 10` took 63 minutes). Most of it is waiting for Windows: creating the GPU machine (3.5 min cold, 75 s
warm), the first `open_viewer` of a new machine (2–3 min cold, about 20 s warm: Sunshine's first launch can take
close to a minute and the first stream sometimes needs a second viewer start; the viewer's logs of each open are kept
in the run's folder), and the restore point machine (create and a point that restarts it, about 3 minutes, plus the
revert). The PC is driven twice per run, for a few seconds each.

## Reading a failure

Each FAIL line says what was seen. A failure is either an app error (what a person would have seen broken) or a test
error (fixed in the test). There are no retries: a check that fails once fails the run.
