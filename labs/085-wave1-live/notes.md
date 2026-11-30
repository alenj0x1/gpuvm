# Lab 085: wave 1 failures on the real machine (shared-mode leak, drop into the picture, viewer exit crash)

Follows lab 084. Windows 10 19045, shell elevated. Machines: `lab085s` (normal-tpl copy, "Internet and local network"),
the e2e runner's own disposables. All deleted at the end.

## 1. Shared mode: a guest reaches the host through the host's LAN address

Tools: `wfpprobe/` (test filters in a dynamic WFP session, gone when it exits), `candidate.ps1` (holds a filter set,
checks the host's own connection to its LAN address, runs `shared-probe.ps1`), `shared-probe.ps1` (from inside the
guest: every host address on 135/445/5985/2179, the gateway, the LAN router :80, DNS through the gateway, 1.1.1.1:443).
Raw lines in `out/shared.jsonl`.

| Arm | host LAN :135 / :2179 | other host addresses | gateway 135/445 | router :80 | internet | DNS | host -> own LAN :135 |
|---|---|---|---|---|---|---|---|
| installed build (before) | **open / open** | closed | closed | open | open | (probe bug) | open |
| block ALE accept, remote = host LAN, flags not loopback | closed / closed | closed | closed | open | open | ok | open |
| block ALE accept, remote = host LAN, arrival = LAN adapter | closed / closed | closed | closed | open | open | ok | **closed** |
| block ALE accept, remote = host LAN, arrival = loopback | open / open | closed | closed | open | open | ok | open |
| fixed build installed (after) | closed / closed | closed | closed | open | open | ok | open |

Findings:
- After ICS translates it, the guest's connection reaches ALE receive/accept from the host's own address, arriving on
  the LAN adapter, without the loopback flag. The host's own connection to its LAN address also arrives on the LAN
  adapter (an arrival-interface rule would cut it) but carries the loopback flag. So "remote address is one of the
  host's own, and not loopback" is exactly the translated guest traffic.
- Fix (`wfp.rs` `refresh_hairpin`): one hard block in GpuVM's sublayer at ALE_AUTH_RECV_ACCEPT_V4, one condition per
  host IPv4 address (WFP ORs them) plus FLAGS none-set IS_LOOPBACK. Put while the shared adapter has its filters
  (network secured, service sweep), removed with the network, refreshed by `NotifyUnicastIpAddressChange` (500 ms
  settle). Not persistent: after a reboot the service puts it with the new addresses.
- Address follow-up checked: a temporary 10.250.85.1/32 on an unused adapter appeared in the filter within 3 s and
  left it within 3 s of removal.

## 2. Drop into the picture: what another program sees of a drag

`drag-signal.ps1` drags a file in Explorer (cancelled with Esc), moves a window by its title bar and draws a
selection, sampling `GetGUIThreadInfo(0)`:

| Action | capture window (class/process) | flags |
|---|---|---|
| idle | none | 0 |
| file drag (OLE) | `CLIPBRDWNDCLASS` / explorer | 0 |
| after Esc, button still down | none | 0 |
| window moved by title bar | `CabinetWClass` | 0x2 (move/size) |
| selection rectangle | `DirectUIHWND` | 0 |

OLE's drag loop holds the mouse on its own `CLIPBRDWNDCLASS` window for exactly the drag. The app now watches that
(every 50 ms while a viewer is open) and shows its drop area when such a drag is over a visible picture, instead of
waiting for the viewer's notice, which the AppContainer viewer never gets.

## 3. Viewer crash dumps when a machine goes away while streaming

`dumpinfo.py` (no debugger on this PC) on both dumps from lab 084: access violation reading address 0 in
`Windows.Gaming.Input.dll+0xd384`, called from `XInputUap.dll` during process exit (loader shutdown after
`exit()`), on the main thread, after the log's last line "Cleaning up platform... done".

- Reproduces every time a machine goes away under a streaming viewer: one dump per such stream in this lab's e2e
  runs (8:47, 9:05), each after "Control stream connection failed: 10004" or "Connection terminated: -1".
- Tried: releasing SDL's gamepad/joystick/haptic subsystems right after the event loop (fork commit b92db16a on
  `fix/wave1-live`). The next dump (9:05) has the same signature, so that wasn't the cause; the change was taken
  back out (pin reverted, fork branch removed).
- What is left is Windows' own XInput stand-in for AppContainers faulting as it unloads at process exit; nothing of
  the stream is lost (the process is already ending). Ways forward, not done: skip DLL teardown at the very end
  (`TerminateProcess` from an atexit handler registered first), or keep XInput from loading in the AppContainer
  (SDL hint) if GpuVM doesn't pass Xbox pads through XInput. Needs symbols (cdb) to say more.

## Note from the e2e runs: 15-machine-ui "resumed: the picture comes back in front from Home"

Failed on both tries. The viewer log shows the stream ended on its own during the pause ("Connection terminated: -1"
about 18 s after the machine was paused), so after Resume there is no picture to bring back. Not touched by these
fixes (no drag, no shared network, no viewer exit involved); a control run on the build without them wasn't done.

## Follow-up: the exit crash's cause (no machine needed)

- Faulting code at `Windows.Gaming.Input.dll+0xd384` (bytes from the dump): `mov rcx,[rip+0xc60c4]; mov rdx,[rcx]` with
  that global null, then a call through `[rdx+0x10]` (Release): Windows.Gaming.Input releasing a module global it has
  already cleared.
- A probe run in a viewer-like sandbox (a GUI exe with a Windows 10 manifest; without the manifest XInput1_4 never
  uses its stand-in) shows: in an AppContainer `XInputGetState` loads `XInputUap.dll` and then
  `Windows.Gaming.Input.dll`; it returns `CO_E_NOTINITIALIZED` on a thread without COM (it works in the caller's
  apartment); `FreeLibrary(XInput1_4)` leaves XInput1_4, XInputUap and Windows.Gaming.Input loaded (XInput1_4 is
  pinned). So no SDL quit can let them go: XInputUap releases what it holds only in the loader's teardown, which
  detaches modules in reverse load order, Windows.Gaming.Input before XInputUap. That is why releasing SDL's subsystems
  (fork commit b92db16a) changed nothing.
- It needs XInputUap to hold a gamepad: a controller connected (this PC has an Xbox 360 controller) and the viewer's
  window focused, as in the e2e streams. A hidden viewer on this PC loads XInputUap but exits cleanly.
- Fix (fork d8bcf035): in an AppContainer, `SDL_XINPUT_ENABLED=0` and `SDL_JOYSTICK_WGI=1` before SDL starts. The
  viewer then loads Windows.Gaming.Input through SDL only (no XInput1_4, no XInputUap), and SDL releases its objects in
  SDL_Quit, before the loader's teardown. Checked sandboxed with no machine: modules as expected, quit and failure
  exits clean, no dump. Not checked here: a stream with the controller seen in a focused window (the live test).
