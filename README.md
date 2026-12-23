English | [Español](README.es.md) | [简体中文](README.zh-CN.md)

<p align="center">
  <img src=".github/assets/logo.svg" width="72" alt="GpuVM logo">
</p>

<h1 align="center">GpuVM</h1>

<p align="center">
  Windows 10/11 virtual machines that use your own GPU — created, started and streamed in one click.
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases"><img src="https://img.shields.io/github/v/release/alenj0x1/gpuvm?label=version" alt="Version"></a>
  <a href="https://gpuvm.alenj.dev/"><img src="https://img.shields.io/badge/website-gpuvm.alenj.dev-2f5bd3" alt="Website"></a>
  <a href="https://gpuvm.alenj.dev/docs/"><img src="https://img.shields.io/badge/docs-English%20%7C%20Espa%C3%B1ol-2f5bd3" alt="Documentation"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/changelog-latest-6b6e75" alt="Changelog"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2f9e6a" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases/latest"><b>Download for Windows</b></a> · <a href="https://gpuvm.alenj.dev/">Website</a> · <a href="https://gpuvm.alenj.dev/docs/">Documentation</a>
</p>

<p align="center">
  <img src=".github/assets/home-en-dark.webp" alt="GpuVM's Home: the machine in use as a hologram cube in its space, with its usage beside it">
</p>

## What it does

- **Every machine, a hologram.** Each machine is drawn as a hologram inside a glass cube: motherboard, processor, memory, graphics card and disk, lit by lightning as each piece works, and following what you change before you save. Turn it, zoom it, and decorate it: its own color, an LED sign running around the glass, stickers and toy-brick figures.
- **Spaces with their own world.** Group machines by what they are for; each space is a world of its own (a studio, a motherboard or a world of blocks by day, evening or night), with Home showing one space at a time. Drag machines between spaces and into the order you like.
- **Games while you wait.** Four small games play in the space of machines (*Overclock*, *Bit by bit*, *Stack* and *Cache*), with your machines as the ships, solo or as a team.
- **English, Spanish and Chinese.** The whole app, the tray and what the service reports follow Windows' language or the one you pick in Settings.
- **Your GPU inside the VM, on any Windows edition.** GPU paravirtualization (GPU-PV) shares the host GPU with the VM, which runs the same driver as the host. No passthrough, no second GPU. Machines run on Windows' Host Compute Service, which only needs Virtual Machine Platform (GpuVM turns it on), so Windows Home works too.
- **Open it in one click.** "Start and open" starts the VM, waits for Windows, fixes the session and the display, pairs the viewer and opens the stream, drawn and encoded by the GPU (Sunshine + NVENC), with sound. A VM that is already on shows its picture in about 14 s, and in about 3 s when you open it again.
- **AI agents use your machines.** GpuVM is an MCP server: Claude Code, connected in one click, or any MCP client works in a disposable Windows machine as a standard user while you watch its cursor, clicks and keys over the picture. A click takes control; administrator rights, network and files are approved in GpuVM, never in the chat, and every session is recorded.
- **GpuVM's own viewer.** Built on Moonlight, it shows the machine inside the app or full screen. **Home** (or Ctrl+Alt+Shift+H) keeps the machine connected, so opening it again goes straight back to its picture. The app's animations stop while a picture is shown, leaving the GPU to the machines.
- **Side panel.** Ctrl+Alt+Shift+G opens a board of widgets beside the picture: machines, actions, the picture's numbers, files, clipboard, captures, a clock, the games and the weather, arranged with **Edit**.
- **No Hyper-V, no PowerShell, fast.** The installer is 47.8 MB (it was 125.6 MB), the app's queries answer in 0–15 ms, a machine starts in 0.8 s (median), a copy of a template takes 0.7 s and a new 20 GB shared disk 0.75 s.
- **Low latency, at your monitor's rate.** From a key, click or mouse move to the change on screen takes about 16.6 ms at 120 FPS or more, about 11 ms more than playing locally. The VM streams at your monitor's refresh rate, where V-Sync adds no latency and stutters halve.
- **A use for each machine.** Games, Movies and video or Work set the frame rate, V-Sync, frame pacing and mouse; codec, image quality and the rest can be tuned per machine.
- **Games mode.** One switch sets up a machine's Windows for games: frames straight on the GPU, processors that don't sleep, OpenGL and Vulkan on the GPU, and NVIDIA DLSS.
- **Gamepads.** Xbox controllers (XInput) connected to your PC reach the VM as an Xbox 360 controller (ViGEmBus, installed by GpuVM).
- **Fixes itself.** It copies the GPU driver again when the host driver changes, puts the Windows session back on the GPU display and matches the display resolution to the picture.
- **Create machines without the installer.** Pick an official Windows ISO and a profile: the image is applied straight to a disk and set up unattended.
- **Stats and options.** Live CPU, memory and GPU usage; processors, memory, disk and stream quality for each VM.
- **Library.** Your own profiles (processors, memory, GPU, disk, ISO, apps, how the picture opens), the disks kept from deleted VMs to create them again, and the ISOs you used.
- **Templates and shared disks.** Save a VM as a template and create new ones on top of it in seconds, kept up to date in the background; keep your game library on a shared disk that moves between VMs, imported from your PC's Steam library.
- **Clean Windows.** Pick a level (privacy, no extra apps, minimal) to cut telemetry, ads, suggestions, Copilot and preinstalled apps, without touching Defender, Windows Update or the firewall.
- **Apps in one step.** 16 apps (game launchers, browsers, media, Discord, 7-Zip, WinRAR, Proton VPN) with search and categories, installed inside the VM only if signed by their publisher or matching a pinned hash.
- **Administrator prompts in the picture.** Windows' administrator prompts in the VM show in its picture, answered with your mouse or keyboard; for a machine you aren't looking at, GpuVM shows them on a card with Allow and Deny, answerable only from your PC. The picture shows a few seconds after connecting, games in exclusive fullscreen too.
- **Files, clipboard and captures.** Drop files on the picture to copy them into the VM, keep your last 8 copies ready to paste, and take screenshots, record or save the last 30 seconds with a shortcut.
- **Restore points, disposable machines, export.** Go back to a restore point in about a second, open a disposable copy of a template that is deleted when it shuts down, and move a machine to another PC as a single `.gpuvm` file.
- **Password lock per machine.** On Windows Pro, Enterprise or Education, a machine can live in its own BitLocker-encrypted disk, with its restore points, captures and settings: only your password (Argon2id) or its 48-digit recovery key opens it. It locks when it shuts down, when GpuVM quits, when you lock your Windows session or the PC sleeps, and after the idle time you choose; locked, it shows only its name and icon and every command, agent and console call on it is refused.
- **Keeps the host apart.** The app runs without administrator rights, and the viewer runs in its own AppContainer, with a pairing identity per machine and network filters that let it reach only the picture of its machine; a Windows service that only GpuVM's own app can use runs the machines, and deleting asks for a Windows administrator prompt. Isolated machines reach the internet but not your PC, your local network, your router, your network's public address or each other, and machines with the local network still can't reach your PC, enforced outside the machine. GpuVM never follows links a machine left in its disk. Each copy of a template gets its own random Windows password, which only the app can show. The clipboard only goes from the PC to the VM, never back.
- **The GPU, per machine.** Sharing the GPU lets a machine talk to your PC's graphics driver, so each machine chooses: your own machines share it, disposable machines and machines for agents get basic graphics unless you pick it, and only the app's window can give it to an existing machine. No machine gets it unless Windows has the July 2026 security update for the shared GPU (CVE-2026-50382).
- **Diagnostics report.** **Settings → Service → Save report** puts the app's and the service's logs in one text file, to attach when reporting a problem.

<p align="center">
  <img src=".github/assets/agents-en-dark.webp" alt="Agents: the agent working, what it has done and its controls, the files it delivers and the history of sessions">
</p>

<p align="center">
  <img src=".github/assets/personalize-en-dark.webp" width="49%" alt="Customize a machine: color, LED sign, stickers and figures">
  <img src=".github/assets/options-en-dark.webp" width="49%" alt="Picture and control: use type, frame rate and the rest">
</p>

<p align="center">
  <img src=".github/assets/create-en-dark.webp" width="49%" alt="Create a machine: sections on the left, summary on the right">
  <img src=".github/assets/games-en-dark.webp" width="49%" alt="Games in the space of machines">
</p>

<p align="center">
  <img src=".github/assets/library-en-dark.webp" width="49%" alt="The Library: profiles, templates, disks and ISOs as cards">
  <img src=".github/assets/settings-en-dark.webp" width="49%" alt="Settings with a live preview of theme and accent">
</p>

## Requirements

- Windows 10 or 11, 64-bit, any edition (Home, Pro, Enterprise, Education, Pro for Workstations).
- Virtualization turned on in the BIOS/UEFI.
- Windows' Virtual Machine Platform: if it is off, GpuVM offers to turn it on, then asks for a restart.
- A GPU with a WDDM 2.5 or later driver that Windows can share with virtual machines (GPU-PV; tested with an NVIDIA GeForce RTX 4060).
- An administrator account on the PC.
- An official Windows 10 or 11 ISO.
- For the password lock only: Windows Pro, Enterprise or Education (BitLocker).

## Install

Download `GpuVM_x.y.z_x64-setup.exe` from [Releases](https://github.com/alenj0x1/gpuvm/releases) and run it. GpuVM installs for every user in Program Files, with the **GpuVM** service, which runs the machines; it needs no PowerShell. The app opens without administrator rights; deleting a machine or a disk asks for confirmation in a Windows administrator prompt. Data that changes (downloaded components, agent data) lives in `%ProgramData%\GpuVM`.

## Quick start

1. Open GpuVM and choose **Create machine**: name, Windows ISO, profile, Windows user and password.
2. Wait until it's ready; Windows finishes its setup on its own in a few minutes.
3. Press **Open**. The machine's picture opens inside GpuVM once it is ready.
4. To let Claude Code use a machine, press **Agents → Connect** and ask it in plain words, for example: *take a disposable GpuVM machine and try my app there*.

GpuVM speaks English, Spanish and Chinese: it follows Windows' language, and **Settings → Appearance → Language** fixes one.

## Documentation

Full guide, CLI reference, architecture and troubleshooting: **[gpuvm.alenj.dev/docs](https://gpuvm.alenj.dev/docs/)** (English and Spanish; the first pages also in Chinese).

## How it works

| Piece | Role |
|---|---|
| `app/` | Desktop app (Tauri 2 + React), unelevated, and the `gpuvm` console. `app/host` is the GpuVM service (`gpuvm-host.exe`): behind a named pipe, its worker runs every command of the app and the console (`app/host/src/commands`: creation, profiles, driver sync, streaming, agent machines), and it runs the machines on the Host Compute Service (`app/host/src/hcs`). |
| `guest/` | Scripts that run inside the VM: first boot, optimizations, streaming, display resolution, administrator prompts, GpuVM's agent. |
| `profiles/` | JSON profiles with inheritance (`balanced`, `max-performance`). |
| `streaming/components.json` | Third-party components pinned by version and SHA-256. |
| `viewer/` | GpuVM's viewer, built from the separate [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) repository and bundled by the installer. |
| `labs/` | Measurements behind each decision. |

## Development

```powershell
npm --prefix app install
npm --prefix app run dev          # UI with sample data in the browser (?mock=empty, ?mock=noservice, ?vms=30)
npm --prefix app run i18n         # every English text has its Spanish and its Chinese (app/src/i18n/es, app/src/i18n/zh)
node tools/screenshots/shoot.mjs  # screenshots for the README, docs and website (needs the dev server on :1430)
npm --prefix app run tauri build  # installer in app/src-tauri/target/release/bundle/nsis/
cargo test --manifest-path app/host/Cargo.toml       # the service's tests
cargo test --manifest-path app/src-tauri/Cargo.toml  # the app's tests
python tests/layers.py            # fast test layers: the UI on sample data, the service on a fake Hyper-V, the MCP contract (GitHub runs them on every pull request)
pwsh -File tests/real/run.ps1     # real layer: the installed app on real machines (elevated; a release needs every layer)
npm --prefix docs run dev         # documentation site
node scripts/site/changelog.mjs   # website (site/): what's new, from the changelogs
npm --prefix app run build:embed  # website: the app's live components (site/assets/embed.js)
python scripts/release.py 1.0.0   # release: changelog, versions, commit and tag (--dry-run, --next)
```

Changes go under **Unreleased** in `CHANGELOG.md` and **Sin publicar** in `CHANGELOG.es.md` until they are released.

The console covers the same features: `gpuvm check`, `new`, `list`, `sync-driver`, `set`, `remove`, `start`, `call` and more, from `C:\Program Files\GpuVM` (see the docs).

## Third-party components

GpuVM downloads and installs these inside the VM, verified by SHA-256:

- [Sunshine](https://github.com/LizardByte/Sunshine) (GPL-3.0) — game stream host. GpuVM's own build of it, [gpuvm-sunshine](https://github.com/alenj0x1/gpuvm-sunshine) (GPL-3.0, with a Windows.Graphics.Capture helper), comes with the installer and goes over it.
- [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) — virtual monitor drawn by the GPU.
- [nefcon](https://github.com/nefarius/nefcon) — driver installer.
- [usbip-win2](https://github.com/vadimgrn/usbip-win2) (BSD-2-Clause) — USB/IP client with Microsoft-signed drivers; it plugs in GpuVM's own USB speaker inside the VM.
- [ViGEmBus](https://github.com/nefarius/ViGEmBus) (BSD-3-Clause) — virtual gamepad bus driver, for the controllers the viewer forwards.

GpuVM's agent ships [Wintun](https://www.wintun.net/) 0.14.1 (WireGuard LLC, unmodified, under its prebuilt binaries license), which gives isolated machines their internet through GpuVM's relay.

On the host, GpuVM's viewer is built on [Moonlight](https://github.com/moonlight-stream/moonlight-qt) (moonlight-qt, GPL-3.0). The fork is kept in the separate [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) repository (branch `gpuvm`), under GPL-3.0, and the installer bundles it.

The app catalog shows each app's own icon, taken from its official installer or website; the icons and names are trademarks of their owners and only identify their apps.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

[MIT](LICENSE). Third-party components keep their own licenses.
