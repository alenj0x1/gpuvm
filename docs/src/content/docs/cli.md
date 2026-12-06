---
title: CLI reference
description: The gpuvm console commands, and every command the GpuVM service runs.
---

GpuVM's console is `gpuvm.exe`, the app itself, installed in `C:\Program Files\GpuVM`. It talks to the GpuVM service through its pipe, as the app does, so it needs no PowerShell and no administrator terminal: the service only accepts the installed `gpuvm.exe`.

```powershell
& "$env:ProgramFiles\GpuVM\gpuvm" <command> [-Parameter value ...]    # PowerShell
"%ProgramFiles%\GpuVM\gpuvm" <command> [-Parameter value ...]         # cmd
```

- The installer puts `gpuvm.com` next to `gpuvm.exe`: a small console program that a terminal runs before the `.exe` of the same name and waits for, and that runs `gpuvm.exe` in the same terminal. Type `gpuvm` (without `.exe`) and the terminal waits for the answer. Scripts call `gpuvm.com`: PowerShell doesn't wait for `gpuvm.exe` itself.
- The folder isn't added to `PATH`; write the full path, or add it yourself.
- `gpuvm help` (or no command) lists the commands.
- Parameters are written as in PowerShell: `-Name value`, a switch alone (`-Start`), or `-Name:value` (`-DeleteDisk:false`). `true` and `false` are switches, `null` is no value, and a value that starts with `{` or `[` is JSON (`-Override`, `-Credential`). Numbers can be written as they are (`-TimeoutSec 30`): the service reads them as numbers where the parameter is a number. A lone first value is the machine's name (`gpuvm start win11`), or the profile for `check` (`gpuvm check balanced`); `profiles` and `templates` take none.
- The answer goes to standard output as JSON (`check` prints a Status / Name / Detail table; add `-Json` for the raw answer). Redirected to a file or another program, the JSON is plain ASCII: accents and symbols are written as `\u` escapes, so any code page reads it the same. Progress lines and `WARNING:` lines go to standard error.
- Exit code: `0` it worked, `1` it failed (the reason is on standard error), `2` the command is unknown or the arguments couldn't be read. Through `gpuvm.com` an unknown command never opens the app.
- `remove` asks for an administrator confirmation (UAC), like the app.

## Commands

| Command | Service command | What it does |
|---|---|---|
| `check` | `Test-GpuVMHost` | Checks whether the PC is ready to create a VM with the given profile. |
| `list` | `Get-GpuVM` | Lists the VMs created with GpuVM and whether their GPU driver matches the host's. |
| `new` | `New-GpuVM` | Creates a Windows 10/11 VM with the host GPU, installed unattended from an ISO, or a copy of a template. |
| `set` | `Set-GpuVM` | Changes an existing VM that is off (profile or override). |
| `remove` | `Remove-GpuVM` | Removes the VM. |
| `rename` | `Rename-GpuVM` | Renames the VM with its folder and disk. |
| `repair` | `Repair-GpuVMState` | Rebuilds the state file of a VM created with GpuVM. |
| `sync-driver` | `Sync-GpuVMDriver` | Copies the host's GPU driver into the guest. |
| `profiles` | `Get-GpuVMProfile` | Lists profiles, or shows one resolved. |
| `templates` | `Get-GpuVMTemplate` | Lists the templates. |
| `start` / `shutdown` / `turn-off` / `restart` | `Invoke-GpuVMPower` | Turns a VM on, shuts Windows down in it, turns it off at once, or restarts it. |
| `call` | any | Runs any [service command](#service-commands) by its name, as the app sends it. |

## Parameters

### check

| Parameter | Default | |
|---|---|---|
| `-Profile` | `balanced` | Profile to check against. |
| `-Override` | | JSON merged over the profile. |

Checks the Windows version, administrator rights, virtualization, Virtual Machine Platform and the Host Compute Service, GPUs Windows can share, the profile against your hardware, free memory, the GPU, disk space, GpuVM's viewer and the streaming components.

### new

| Parameter | Default | |
|---|---|---|
| `-Name` | required | Letters, numbers, `_` or `-`, up to 40 characters. |
| `-IsoPath` | required without `-Template` | Windows 10/11 ISO. |
| `-Template` | | A template to copy instead of installing from an ISO. |
| `-Profile` | `balanced` | |
| `-Override` | | JSON merged over the profile. |
| `-Edition` | profile's `guest.edition` (`Pro`) | Windows edition from the ISO. |
| `-Credential` | required with `-IsoPath` | Local account of the guest, as JSON: `{"user":"me","password":"..."}`. |
| `-Start` | | Start the VM when it's created. |
| `-Disposable` | | A disposable machine, deleted when it is turned off. |

### set

`-Name` (required), `-Profile`, `-Override`. The VM must be off. Without `-Profile` it starts from the VM's current settings; with `-Profile` it keeps the disk, folder and picture preferences.

### list

`-Name` (default `*`). Shows name, state, profile, backend, CPU, memory, GPU, driver version, whether the driver is in sync and the edition.

### sync-driver

`-Name` (required), `-ShutdownIfRunning` (shuts the VM down, syncs and starts it again). Use it after updating the NVIDIA driver.

### remove

`-Name` (required), `-DeleteDisk` (also deletes the VM folder and disk; can't be undone).

### rename

`-Name` and `-NewName` (required). The VM must be off. Renames it, its folder and disk, and keeps its settings, the viewer's pairing and shared disks. The new name follows the same rules as `new`; if a step fails, what was already renamed is undone.

### repair

`-Name` (required), `-Profile` (default `balanced`), `-Override`. Rebuilds `gpuvm.json` of a VM created with GpuVM whose state was lost. The VM must be off. If the guest hasn't booted yet, it also recovers the Sunshine password from its disk.

### profiles

`-Name`, `-Override`. Without a name it lists the profiles; with a name it shows the profile with inheritance and override applied.

### start, shutdown, turn-off, restart

`-Name` (required). `shutdown` asks Windows in the VM to shut down; `turn-off` cuts the power at once.

### call

`call <Command>` followed by `-Parameter value` pairs, or by one JSON object with the arguments (for nested values):

```powershell
gpuvm call Get-GpuVMTemplate
gpuvm call Set-GpuVMStreamingClient -Name win11 -Fps 60
gpuvm call Set-GpuVMStreamingClient '{"Name":"win11","Fps":60}'
```

Only names of GpuVM commands are sent; the service refuses any command it doesn't run. What only the person decides is refused from the console and stays in the app: answering agents' requests and offered files (`Resolve-GpuVMAgentRequest`, `Resolve-GpuVMAgentOffer`), answering administrator prompts (`Resolve-GpuVMAdminPrompt`), the agents' settings and history, stopping or pausing agent sessions, and which machines agents use (`Set-GpuVMUse`, `Set-GpuVMAgentUser`). See [The app and the console](/docs/architecture/#between-the-app-and-the-service).

## Examples

```powershell
cd "$env:ProgramFiles\GpuVM"
.\gpuvm check -Profile max-performance          # check the PC
.\gpuvm new -Name win11 -IsoPath D:\Win11.iso -Profile max-performance -Credential '{"user":"me","password":"..."}' -Start
.\gpuvm list                                     # VMs and whether their driver matches the host's
.\gpuvm sync-driver -Name win11                  # after updating the NVIDIA driver (VM off)
.\gpuvm set -Name win11 -Profile balanced        # switch profile (VM off)
.\gpuvm rename -Name win11 -NewName games        # rename (VM off)
.\gpuvm remove -Name win11                       # add -DeleteDisk to delete the disk too
```

## Service commands

Besides the commands above, the service runs these, used mainly by the app. Run any of them with `gpuvm call <Command>`:

| Command | What it does |
|---|---|
| `Get-GpuVMOverview` | Every GpuVM machine with its state and live usage (CPU, memory, GPU). `options.diskBudget` says how far its disk can grow, counting the room promised to the other machines on that drive. |
| `Get-GpuVMHostInfo` | Host threads, memory and GPU name, and as `disk` the room a new machine's disk has on GpuVM's drive once every machine's disk there is full, keeping 20 GB for Windows. |
| `Get-GpuVMPlatform` | Whether this PC can run GpuVM's machines: `backend` (`hcs`), `platform` (Virtual Machine Platform: `Enabled`, `Disabled` or `Unknown`), `ready`, `restartPending` (turned on, waiting for a restart) and `canEnable`. |
| `Enable-GpuVMPlatform` | Turns on Windows' Virtual Machine Platform, which machines run on. Returns `enabled` and `restartNeeded`: Windows finishes it at the next restart. Needs administrator; supports `-WhatIf`. |
| `Restart-GpuVMHost` | Restarts this PC in 5 seconds to finish turning on Virtual Machine Platform. Only while that is pending; supports `-WhatIf`. |
| `Get-GpuVMIsoList` | Windows ISOs in Downloads and Desktop. |
| `Invoke-GpuVMPower` | `-Action` `Start`, `Shutdown`, `TurnOff`, `Restart`, `Pause` or `Resume` on any VM. |
| `Set-GpuVMGuestCredential` | Saves the guest account (DPAPI) for a VM. GpuVM reaches Windows inside the machine through its agent. |
| `Get-GpuVMGuestPassword` | The Windows account and password GpuVM keeps for a VM. Only the GpuVM app can run it; the console and agents can't. |
| `Reset-GpuVMGuestPassword` | Gives a running VM a new random Windows password (its automatic sign-in follows). With `-IfPending`, only a template copy still waiting for its own and ready for it, without waiting. App only. |
| `Set-GpuVMStreamingClient` | Changes how the VM's picture opens. Doesn't need the VM off. See [below](#set-gpuvmstreamingclient). |
| `Connect-GpuVM` | `-Name`, `-Pair`, `-Monitor`, `-MemoryGB`. Gets a machine ready for GpuVM's viewer (driver, start, Windows, session, display, pairing) and returns the stream arguments (`viewerLaunch`); the app opens the viewer itself. See [Streaming](/docs/streaming/#from-powershell). |
| `Get-GpuVMViewerIdentity` / `Get-GpuVMViewerSandbox` | `-Name`. The VM's pairing identity, for the viewer the app is about to start / the AppContainer of a VM's viewer (without `-Name`, every VM's, with `complete` false while one can't be named), so the app can make it before pairing and remove those of deleted VMs. Only from the app, except that the console may ask for one VM's sandbox by `-Name` (`gpuvm connect` makes it before pairing); agents can't. See [The viewer](/docs/architecture/#the-viewer). |
| `Get-GpuVMAdminPrompt` | The Windows administrator prompts open in running GpuVM machines: `name`, `id`, `app`, `publisher`. Asks GpuVM's agent in each machine; the app polls it every second. |
| `Resolve-GpuVMAdminPrompt` | `-Name`, `-Answer` `Allow` or `Deny`, `-PromptId` (the `id` from `Get-GpuVMAdminPrompt`). Presses Yes or No in the VM through GpuVM's agent, only if that prompt is still the one open; otherwise it fails and presses nothing. Only from the app. See [Administrator prompts](/docs/streaming/#administrator-prompts). |
| `Update-GpuVMSettings` | Applies processor, memory or GPU even if the VM is running: validates, shuts it down, applies and starts it again; restores the previous settings if it can't start. |
| `Set-GpuVMGpu` | `-Name`, `-Shared` (`$true` or `$false`), `-ShutdownIfRunning`, `-Override`. Shares this PC's GPU with a VM or takes it away. It needs the VM off; `-ShutdownIfRunning` shuts it down, applies (with the processors, memory and disk in `-Override`, so it restarts once) and starts it again, going back to the previous settings if it doesn't start. Turning it on copies the driver, and is refused while this PC's Windows lacks the July 2026 fix (CVE-2026-50382). Only from the app. See [The GPU, per machine](/docs/architecture/#the-gpu-per-machine). |
| `Set-GpuVMGames` | `-Name`, `-Games` (an object with any of `on`, `directGpu`, `cpuAwake`, `openGl`, `dlss`, `nvidiaUpdates`, each `$true` or `$false`), `-ShutdownIfRunning`, `-Override`. Changes the VM's games mode. `on`, `directGpu`, `openGl` and `dlss` change its Windows and need it off; `-ShutdownIfRunning` shuts it down, applies (with the processors, memory and disk in `-Override`, so it restarts once) and starts it again, and a change that can't finish leaves the machine as it was. `cpuAwake` and `nvidiaUpdates` apply at once. Only from the app. See [Machine](/docs/using-the-app/#machine). |
| `Get-GpuVMHome` | What the app's Home shows: the last machine opened, which machines fit in memory and what needs attention. |
| `Stop-GpuVMAll` | Shuts down every running GpuVM machine cleanly, all at once. |
| `Send-GpuVMClipboard` | Puts text into the VM's clipboard (only from the PC to the VM). |
| `Set-GpuVMNetworkIsolation` | Turns the VM's network isolation on (the default) or off. It applies at the machine's next start; agent machines are always isolated. See [Network isolation](/docs/architecture/#network-isolation). |
| `Get-GpuVMCleanup` / `Set-GpuVMCleanup` | The Windows cleanup levels / applies one to a VM. |
| `Get-GpuVMMonitor` | This PC's monitors, left to right (`id`, name, size, refresh rate, which one is primary), to choose where a VM opens. |
| `Get-GpuVMApp` / `Install-GpuVMApp` | The app catalog / installs apps in a VM (starts it if needed). Apps already installed are left as they are; `-Reinstall` uninstalls them first and installs them again. |
| `Get-GpuVMInstalledApp` | `-Name`. The catalog apps installed in a VM: checked inside Windows while it runs, the last ones seen while it is off. |
| `Uninstall-GpuVMApp` | `-Name`, `-App`. Uninstalls apps with each one's own uninstaller, silently (starts the VM if needed). Battle.net's has no silent mode: it opens on the VM's desktop to finish there. |
| `Add-GpuVMIso` / `Remove-GpuVMIso` | Remembers an ISO in the library / forgets it (the file stays). |
| `Get-GpuVMDisk` / `Restore-GpuVM` / `Remove-GpuVMDisk` | The disks in the GpuVM folder / creates a VM again from a kept disk / deletes a free disk. |
| `Get-GpuVMBase` / `Remove-GpuVMBase` | The prepared Windows bases (one per ISO and edition) / deletes one; the next VM with that Windows prepares it again. |
| `Save-GpuVMProfile` / `Remove-GpuVMProfile` | Creates or updates a user profile / deletes it. |
| `New-GpuVMTemplate` / `Get-GpuVMTemplate` / `Remove-GpuVMTemplate` | Saves a stopped VM as a template / lists templates (with `stale`, `updating` and `layers`) / deletes one no VM is built on. |
| `Update-GpuVMTemplate` | `-Name` or `-Stale` (every template that needs it), `-Force`. Brings a template up to this GpuVM's Sunshine (and agent, for an agent template) as a read-only layer on top of it: a temporary copy gets the install once, shuts down cleanly and its disk becomes the newest layer, so copies don't install them one by one. Copies made before keep their layer. The app runs `-Stale` 10 minutes after it opens and every hour; that run waits, and tries again later, while the copy wouldn't fit in the free memory, an agent session is at work or a disposable machine is on. |
| `New-GpuVMSharedDisk` / `Get-GpuVMSharedDisk` / `Connect-GpuVMSharedDisk` / `Disconnect-GpuVMSharedDisk` / `Import-GpuVMSharedDisk` / `Remove-GpuVMSharedDisk` | Shared disks: create, list, attach, detach, copy a folder of this PC into one, delete. |
| `Move-GpuVMHyperVMachine` | `-Name` (optional). Moves the machines that GpuVM made with Hyper-V before 1.2 to the Host Compute Service: the same disk, restore points, settings and saved password. A machine that is on in Hyper-V is left until it is shut down there; shared disks have to be connected again. The app runs it when it starts. Needs administrator; supports `-WhatIf`. |
| `Get-GpuVMRestorePoint` / `New-GpuVMRestorePoint` / `Restore-GpuVMRestorePoint` / `Remove-GpuVMRestorePoint` | Restore points of a stopped VM: list, save, go back (`-SaveCurrent` keeps how it is now as a new point first), delete. |
| `Export-GpuVM` / `Get-GpuVMImportInfo` / `Import-GpuVM` | Saves a stopped VM to one `.gpuvm` file, without its Windows password / reads what a file holds / creates a VM from it, with its own streaming identity. |
| `Set-GpuVMDisposable` / `Remove-GpuVMDisposable` | Keeps a disposable machine as a regular one / deletes the disposable machines that are off. |
| `Send-GpuVMFile` / `Get-GpuVMExplorerSelection` | Copies files and folders from this PC, or from another running VM, into a VM's `Desktop\Received` / what is selected in a VM's File Explorer. |
| `Stop-GpuVMTransfer` | `-TransferId`. Cancels the `Send-GpuVMFile` started with that `-TransferId`. |
| `Set-GpuVMUse` / `Install-GpuVMAgent` / `Uninstall-GpuVMAgent` | Makes a VM an agent machine or a person's again / installs or removes GpuVM's agent inside it. The other `*-GpuVMAgent*` commands serve the [Agents](/docs/agents/) section and the MCP server. |
| `Get-GpuVMLockStatus` | `-Name` (optional). Whether this Windows edition supports the [password lock](/docs/lock/), the idle preference and each machine's lock state (`plain`, `locked`, `unlocked` or `damaged`), with what stays outside its encryption. |
| `Lock-GpuVM` | `-Name` or `-All`. Shuts a machine with a lock down (cleanly, then turned off) and locks its vault. |
| `Get-GpuVMCapture` | `-Name`. The captures kept in an unlocked machine's vault. Exporting one (`Export-GpuVMCapture`) is only for the app. |
| `Start-GpuVMWipeFreeSpace` / `Get-GpuVMWipeFreeSpace` / `Stop-GpuVMWipeFreeSpace` | Overwrites a drive's free space in three passes / its progress / stops it. Machines can't start while it runs. |

`Remove-GpuVM`, `Remove-GpuVMDisk`, `Remove-GpuVMBase`, `Remove-GpuVMSharedDisk`, `Remove-GpuVMTemplate`, `Remove-GpuVMRestorePoint` and `Uninstall-GpuVMAgent` need a UAC confirmation, from the app and from the console ([Architecture](/docs/architecture/#between-the-app-and-the-service)). Every command on a locked machine is refused with the code `locked`, and unlocking, putting a lock on a machine, changing its password and removing it only work from the app ([Password lock](/docs/lock/#while-its-locked)).

### Set-GpuVMStreamingClient

| Parameter | |
|---|---|
| `-Name` | Required. |
| `-Resolution` | For example `2560x1440`. |
| `-Fps` | 10–480, or `0` for the host monitor's refresh rate, read every time the VM opens. |
| `-BitrateKbps` | 0–500000; `0` lets the viewer choose it from the resolution and FPS. |
| `-Codec` | `auto`, `H.264`, `HEVC` or `AV1`. |
| `-DisplayMode` | `fullscreen`, `windowed` (a resizable window the size of the resolution) or `borderless`. |
| `-VSync` | `true` or `false`. Unset leaves it as is. |
| `-FramePacing` | `true` or `false`. Turned off whenever V-Sync is off. |
| `-Mouse` | `capture` (the VM takes the mouse, for games) or `absolute` (the pointer moves freely, as in remote desktop). |
| `-Monitor` | The monitor the VM opens on: an `id` from `Get-GpuVMMonitor`, `primary`, or `default` to follow the app's choice in Settings. |

```powershell
gpuvm call Set-GpuVMStreamingClient '{"Name":"win11","Fps":0,"VSync":true,"FramePacing":false,"Mouse":"capture"}'   # the "Games" use
```
