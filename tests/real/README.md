# Real layer (layer 4)

A short run against the installed GpuVM and real Hyper-V machines. It checks only what the three fast layers
(`app/tests/ui`, the service on a fake Hyper-V, the app crate's MCP contract) can't simulate: a real guest, a real GPU
partition, the viewer's picture and sandbox, the person's real mouse and keyboard, Windows' own notification and
administrator prompt, a real disk going back to a restore point, and the network a machine really gets.

```
pwsh -File tests/real/install.ps1        # build HEAD gently and install it (records which commit is installed)
pwsh -File tests/real/run.ps1            # one run
pwsh -File tests/real/run.ps1 -Repeat 10 # the confidence check: ten runs in a row
pwsh -Command "& tests/real/run.ps1 -Only 'viewer','agent tools'"   # some steps only (never recorded)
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
- Nobody using the mouse or keyboard during five short moments. Before each, the run waits up to a minute for five
  quiet seconds; if they never come, those checks are NOTRUN and the layer isn't recorded.

## How a run goes

One disposable machine with the PC's GPU (`e2e-gpu-…`) serves the agent's, the viewer's and the person's checks, then
is destroyed. A
disposable can't have restore points (turning it off deletes it), so a second, small machine (`e2e-rp-…`) is created,
kept as a normal machine, and deleted with its disk at the end. Everything the run makes is removed in its own
`finally`, and again by the next run's preflight if a run was killed.

Every check has a fixed id. A run that stops early records each id it didn't reach as FAIL. When Windows resets the PC's
display driver during a run (System event 4101), the run stops after that step with `GPU RESET` and records the rest as
not run: the desktop may no longer draw, so nothing measured after it is about GpuVM. With `-Repeat`, no further
run starts after a reset. The driver's watchdog dump, which Windows deletes seconds after writing it, is copied into the
evidence folder as `gpu-reset-*.dmp` for WinDbg. Each run writes its
evidence (screenshots, the guest's GPU probe, the service's answers, the MCP session's log, the app's log lines) to a
folder under `%TEMP%\gpuvm-real-<time>\run-NN`, with each step's time in `steps.json`. A flash check that fails
keeps the frames before and after the flash, and the viewer's log of the picture moment is kept before the viewer ends
(its sandbox, logs included, goes with the machine).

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
| R22 | `open_viewer` brings the picture back in front of the window the person is typing in (Notepad), which keeps the keyboard | The real viewer coming back after Home, and Windows' foreground rules |
| R23 | `destroy` removes the disposable, its folder and its disk | Real files and Hyper-V |
| R24 | `restore_point_create` saves a point of a kept machine | Real differencing disks; the machine restarts |
| R25 | `restore_point_revert`, allowed on the dock, takes the disk back: the later file is gone, the earlier one is there | The real disk revert (the old suite never ran it: its machine was always disposable) |
| R26 | The kept machine is deleted with its disk | Real files, the console's confirmation |
| R27 | Nothing the run made is left: machines, folders, viewers, the MCP server, the firewall rule | The PC itself |
| R28–R29 | `host.log` and `app.log` got no unexpected error during the run (in `app.log` also its plain sentences: "couldn't", "can't", "failed"), and `app.log`'s last start line is the running GpuVM's | The installed app's own logs, which catch errors no check asked about |
| R30–R43 | The agent's tools in the machine's Windows: Notepad and Paint started with `run` come in front; `type`, `key` (repeat too), `act`, `scroll`, `click` (right and double), `drag` (strokes, toX/toY, a path), `ui_tree` and `ui_invoke` (setValue, a menu, its dialog); `run` with cmd and a cwd; `send_file` of a file and of a folder, allowed on the dock, arrive whole in Desktop\Received; winget works with no msstore source; the agent's work is being recorded | A real guest desktop, input path and file transfer, read back from files the guest saved |
| R44–R45 | The viewer keeps the NVIDIA GPU at full clocks, and a machine with the GPU streams in 4:4:4 | The real decoder and driver, read from the viewer's log |
| R46–R55 | The person's picture: a click gives it the keyboard; Ctrl+Alt+Shift+P (screenshot), R (an H.264 video), X (full screen and back), C (frees the mouse held for games), G (the side panel at the picture's right edge), B (a clip of the last 30 s when on, "turn it on" when off), H with "Disconnect it" (the viewer ends); Actions' full screen (the panel follows) and Disconnect (open_viewer brings it back in front) | Real keys read by the real viewer, real files in Pictures and Videos, the pointer's real clip |
| R56 | A machine without a GPU shows its picture, in 4:2:0 decoded by this PC's GPU | The real encoder on the guest's CPU |
| R57–R64 | Hovering never takes control; the person's typing reaches Notepad; a key while the agent works takes control and doesn't reach the machine; an administrator prompt with the picture on screen is answered in it (Escape, no consent.exe left); a file dragged from Explorer arrives; the Clipboard and Capture widgets; a paused machine's picture stands still and moves again once resumed | Real mouse and keyboard, the guest's secure desktop, Windows' drag and drop and clipboard |
| R65–R71 | What is drawn over the picture: the agent's, the control and the recording notches (dark, no pale box), only the agent's cursor where it clicked, the notch staying put when the panel opens, Take control reachable after the panel closes, the agent's notch where the person placed the notices | Pixels on the real screen and real window stacking |
| R72–R79 | No white or black flash and no captioned window: pages opening (within 3 s), the theme switching, a dock appearing, the panel closing, going Home, the viewer closing, the agent destroying its machine (nothing of it left); at the end no captioned window and GpuVM responds | DWM and WebView2 drawing real windows, filmed |
| R80–R85 | Games mode in the machine's Windows: applied with a restart, NVIDIA's nvapi kept as nvapi64_orig.dll and NGXCore pointing to HostDriverStore, OpenGL and Vulkan files kept (64 and 32 bit), OpenGL drawing on the NVIDIA GPU, pairing off, processors awake, games.json and the updater's firewall rule following NVIDIA updates (no restart); Off puts NVIDIA's files back and leaves nothing | The real driver files the GPU partition brings, read in the guest (and as SYSTEM through GpuVM's host) |
| R86–R87 | The machine's copy of Windows got its own password when it was made, it isn't in the registry as plain text, and the machine still signs in by itself | The guest's real accounts and registry |
| R88–R93 | The tray: close hides to it (icon in the notification area), left click brings the window back, right click offers Open GpuVM and Quit, Quit with a machine on keeps GpuVM watching until "Stop watching and quit", and GpuVM opens again; Settings > Service stops and starts the service as Windows reports it; a request's notification stays 10 s; the hidden event and tray windows exist | The real shell, tray menu, toasts and Windows service |
| R94–R97 | The title bar (minimize, back, maximize to the work area, restore); Library's Create disk (the disk is deleted afterwards); Time to answer at its minimum ends an unanswered request within 120 s; a second agent's take_machine shows a dock | Real window states, a real shared disk, the service's real timer and a second real MCP session |

Real input (the person's mouse and keyboard) is used in five short moments, each after the run's wait for five quiet
seconds: the picture moment (R16–R18, R46–R70 except R53, R56, R64 and R71: clicks, keys, hovering, a drag from Explorer),
the Deny on the administrator card (R21), the Settings moment (the Time to answer slider's keys; with no agent
holding the machine, a click on the picture that holds the mouse for games and Ctrl+Alt+Shift+C that frees it), the picture back (Ctrl+Alt+Shift+B and H),
and the tray (clicks on its icon and menu). Everything else that needs the app's buttons goes through UI Automation: the
docks' Allow, the panel's widgets, Settings' radio buttons, the machine page's Games options (the console refuses
games mode: it is the person's to change), the title bar, the Library; the console's delete confirmation (a Win32
dialog that .NET's UI Automation can't invoke) gets its Yes through the dialog's own button message.

The person's settings a check needs changed are read first and put back at the end of that check, and again in the
run's `finally` if a check stopped: the last 30 s, going Home from a machine, closing the window, machines on quit,
administrator prompts after quitting, the theme, whether the notices show over the picture, the service's mode
and the time to answer. The run prints which it put back. Where the person placed the notices is never moved: R71
checks the agent's notch shows at that place. A service that starts with Windows is switched to start on demand by
the elevated run itself (from GpuVM it would ask for administrator permission) and set back to how it started, delayed
or not. The PC's clipboard is copied with every format it holds and put back as it was; when a format can't be read
back, R62 is NOTRUN.

## How long it takes

Measured on an RTX 4060 PC with the template warm: a full run takes about 17 minutes (992 s). By step: creating the
GPU machine about 1 min; GPU, mock drift, guest security, notification, admin prompt, tray, destroy and service under
30 s each; network 30 s; games mode 2 min (two restarts of the machine); the viewer 1–2 min (Sunshine's first launch
can take close to a minute and the first stream sometimes needs a second viewer start; the viewer's logs of each open
are kept in the run's folder); the agent's tools 1 min; the person's moment 2.5–3 min (the clip of the last 30 s alone
takes 20–30 s to be written); Time to answer at its minimum 1.5 min (the request has to run out); pages 40 s; and the
restore point machine about 3 minutes (create, a point that restarts it, the revert). A cold template adds about
2.5 minutes to the machine and 2 to the first viewer, so the confidence check (`-Repeat 10`) takes about 3 hours. The
PC's mouse and keyboard are driven in five short moments per run.

## Reading a failure

Each FAIL line says what was seen. A failure is either an app error (what a person would have seen broken) or a test
error (fixed in the test). There are no retries: a check that fails once fails the run.
