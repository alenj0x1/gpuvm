# Changelog

All notable changes to GpuVM are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

[Español](CHANGELOG.es.md)

Changes waiting for the next version sit under **Unreleased** at the top (this section only exists while there are some, and the docs site doesn't show it); `scripts/release.py` turns it into the new version.

## [1.7.1] - 2026-12-24

### Fixed
- "The viewer closed as it started", shown when the viewer can't start, was always in English. It is now in Spanish and Chinese too.
- Updating a template could delete a disk that a machine uses, and that machine's Windows with it, when `template.json` had been put back from a backup. The disk now stays.
- Deleting a template, or cleaning up after an update that was cut short, is refused while a machine's disk can't be read or, for an update, while a machine is locked: it could be built on it.
- A new machine whose settings couldn't be saved (a full disk, for one) stayed half made, with its name taken and no way to delete it. Now nothing of it is left.
- If the PC lost power while a machine was being created, the machine stayed half made, with its name taken, and GpuVM couldn't delete it. It can be deleted from its menu now.
- A machine isn't started, nor its picture opened, while Windows can't say which addresses and routes this PC has: it could have been put on a VPN's or your network's own range, or the picture's sandbox left without its blocks.
- When Windows refused a change to GpuVM's network filters, some of the old ones could stay without anyone knowing, such as permission to reach an address that another machine now has. The whole change is now undone and said.
- The filter that keeps shared machines off this PC's other addresses is checked every minute, and not only when an address changes.
- Any program of this PC could keep the isolated machines from starting by taking the name of GpuVM's network lock. The lock is now a file only Windows and administrators can touch.
- GpuVM's folder is also taken back for administrators when its permissions have an entry GpuVM can't read or that applies with a condition.
- Starting or turning off a machine could wait up to five minutes, or not wait for another one, when another program of this PC had taken the name of GpuVM's power lock. It is a protected file too now.
- A machine's settings could be lost if Windows failed halfway while saving them. The save is tried again, and the new copy is never deleted when it is the only one left.
- Copying a template's disk, or applying Windows to one, could pass for finished when a write fell short or its result couldn't be read. It is an error now.
- **Virtual Machine Platform** could stay "Unknown" until the service restarted after an ISO's images were read, and the monitors could come out empty while one was being connected.
- The pointer kept inside the picture could stay there after an administrator's question, or with the picture partly outside the screen.
- A command an agent runs in a machine always answers in its time, and a timeout ends everything the command started. A program that never stopped printing, or that left another one running, could keep it waiting for ever.

### Security
- Inside the machines, GpuVM's agent never starts its session helper for an administrator when Windows can't say who is signed in, never follows a link when it reads or writes a file for the service, and leaves no copy of a password in memory. Machines get the new agent (0.7.1) the next time GpuVM updates it.
- The machine lock leaves no loose copies of a password or recovery key in memory, and an answer BitLocker doesn't give is an error: a lock that couldn't be read counted as open.
- Sunshine's login isn't sent when Windows can't check its certificate.
- Files dropped by a program that hides who it is are refused, and a copied or dropped list of files is checked before Windows reads it.
- The programs in the installer no longer carry the folders of the PC that built them.

## [1.7.0] - 2026-12-23

### Added
- **Simplified Chinese.** GpuVM speaks Chinese as well as English and Spanish: the app, the tray and the notifications follow Windows' language or the one chosen in **Settings → Appearance → Language**, and the administrator's confirmation and the installer follow Windows'. The README and the documentation's introduction, requirements and installation pages are in Chinese too. Thanks to [SkyearGuan](https://github.com/SkyearGuan) ([#50](https://github.com/alenj0x1/gpuvm/pull/50)).

### Fixed
- A list or menu opened just after the page scrolled could close by itself before you chose anything. It now closes only when the page moves under it.

### Security
- Sending a file to a machine never reads one that only administrators can read. It missed files that name Windows' other group of administrators, the one for accounts of this PC.

## [1.6.2] - 2026-12-23

### Added
- When a controller is connected but another program hides it from the others (HidHide), the picture says **Another program is hiding your controller**, instead of the controller just not working in the machine.
- The **Agents** page lists under **Requests** the ones that ran out of time without your answer (the last five of the last day, while the GpuVM service keeps running), marked **No answer**. Deliveries already showed theirs as **Expired**.

### Changed
- The service's log, which **Settings → Service → Save report** includes, now says when a machine was created (for you, for which agent or from the console, from which template and how long it took), when a creation failed and why (at most 30 an hour of the ones you didn't ask for), and when an agent's request or file offer expired with no answer. Those lines never carry the machine's name, the file's name or what the agent wrote in its request, and nothing an agent writes can pass for a line of the log.
- The service's log and its power log tell which machine a line is about by its id instead of its name, so a machine you lock later doesn't leave its name there.

### Fixed
- Controllers work in the machines again. Since the viewer runs in its sandbox, Windows gives it no controller; the GpuVM app now reads them (Xbox controllers and those that act as one, up to four) and hands them to the viewer, with rumble. Only the machine whose picture is in front gets the input. What you pressed before leaving the picture never arrives later, and a button you are already holding as you come to it counts once you press it again.
- When an agent asked for permission, offered a file or needed you while GpuVM was closed, nobody told you and the request expired in silence. GpuVM now starts in the tray, without opening its window or taking the focus, and shows its usual notification. Nothing is approved from there: you still answer in GpuVM.
- With GpuVM closed, an agent that runs as administrator opened GpuVM as administrator too when it showed you a machine. GpuVM now opens as you would open it, without those rights.
- What an agent had asked is withdrawn when you stop its session or it closes, instead of waiting and ending as expired; a stopped agent is told so.
- The first start after an install no longer writes "viewer sandbox: The GpuVM service isn't running." in GpuVM's log: it waits for the service, which starts with the app, and writes it only when the service runs and still doesn't answer.
- Some messages about agents and their requests, their machines, the lock and the network filters showed in English with the app in Spanish.
- Opening a machine, or the agent's recording of it, just after its Windows started could fail with "Failed to initialize video capture/encoding. Is a display connected and turned on? (Error 503)", because the machine's screen wasn't ready yet. GpuVM now waits a moment and opens it once more before showing the error.
- Deleting or turning off a machine while the agent's recording was still opening it no longer leaves "The viewer closed before showing the picture" as an error in GpuVM's log.
- After GpuVM ended unexpectedly with a machine on screen, an agent that opened that machine again was told that you already saw it while GpuVM was still starting. It now waits for the picture.
- When an agent opened a machine set to full screen while you were in another program, GpuVM's window could stay empty over the picture. The picture now comes out on top.
- The administrator's confirmation for a delete stayed on screen after its two minutes, when answering **Yes** no longer did anything and the error didn't say why. It now closes by itself, and GpuVM says that it ran out of time.
- With the app in Spanish, files sent from a machine's **Files** and **Clipboard** panels arrived in a second folder, **Recibidos**, instead of the machine's own **Received** folder.
- When the service took more than three minutes to answer, an action that was waiting behind it said "That took too long; try again." and could still happen afterwards. Now it doesn't.
- After you took control of a machine as the agent's command was ending, the notice over the picture could keep saying that the agent was working, with **Take control**, until something else changed.

## [1.6.1] - 2026-12-09

### Changed
- The request dock and the **Agents** page show the agent's own words without the vertical line beside them.
- **Settings → Service → Save report** is quicker with long logs: it reads only the end of each log, the 3000 lines the report keeps, instead of the whole file. The report is the same.

### Fixed
- Stopping the GpuVM service from **Settings** no longer writes "The GpuVM service is stopping/stopped" as errors in GpuVM's log and diagnostics report: it is a state you chose, not an error.
- **Save 30 s** in the viewer's side panel stayed unavailable after you turned on **Save the last 30 s** in **Settings → Captures**: the panel kept the setting it had read before. It now follows it.
- Opening a machine, or the agent's recording of it, could fail with "Sunshine isn't answering", "Socket operation timed out" or "Failed to connect to" when the machine restarted while it opened, as when **Shut down and apply** changed **Games** right after it started, and the next opening took a minute longer; an agent's open_viewer could also answer that the viewer closed when only the recording's opening had failed. The opening now waits for the machine and its streaming to come back, starts over when the machine restarted and came back while it waited, and opening the machine while the recording's viewer is still starting shows the picture once it is ready instead of never.
- Turning off a disposable machine could leave an error in the service's log when the app deleted the machine while it was still going off. A machine's power-off and its deletion now take turns.
- **Keep** on a disposable machine that had just been created or was opening could be undone a few seconds later: GpuVM, finishing the machine's setup, saved its state as it had read it before, and the machine counted as disposable again, so it could be deleted when turned off and couldn't keep restore points. Keeping a machine now always holds, saves of a machine's state take turns, and the setup GpuVM finishes while a machine opens saves only what it changed, so it no longer undoes a setting you changed meanwhile.
- An agent could ask GpuVM to give you less than a minute to answer it, down to 10 seconds, although **Settings → Agents → Time to answer** starts at 1 minute; a time of less than a minute saved by hand counted too. You now always get at least 1 minute, and `Set-GpuVMAgentSettings -ApprovalTimeoutSec` refuses less than 60.
- **Allow for this task** on an agent's request kept allowing that agent's later requests of the same kind on that machine after it let go of the machine and took it again, even for another task. It now ends when the agent releases the machine, so a new task asks you again.
- An agent's **restore_point_revert** never found the restore point it named, even after the person allowed it, and answered that it didn't exist. It finds it by id or label again.
- An agent whose request ran out in GpuVM just as its wait for your answer ended was told you hadn't answered yet and to try again later, though the request was already gone. It's now told the request expired without an answer, as when it runs out while the agent waits.
- Pressing **Settings → Service → Save report** twice in the same second kept only the second report: it was saved over the first. Another report in the same second is now saved as `GpuVM-report-<time> (2).txt`, `(3)`…, never over an earlier one.
- An agent that asked for your permission with a short wait withdrew the request as soon as its wait ended, so the dock showed it only for a moment. A request now stays open at least a minute, the shortest **Time to answer**.
- After you gave a machine back to its agent (**Return to agent** or Ctrl+Alt+Shift+A) and took control again within a few seconds, with a click, a key or **Take control**, the next **Return to agent** sometimes did nothing: the status notch stopped saying **You took control** for a few seconds and the agent kept waiting with the machine paused. GpuVM mistook your new take-control for the one you had just ended. Giving the machine back now works every time, also when you press Ctrl+Alt+Shift+A right after the click or key that took control, before GpuVM had paused the agent.
- **Disconnect** in the side panel's **Actions** closes the picture at once, and so does **Home** when **Going back to Home from a machine** is set to **Disconnect it**: before, the picture grew back to full width as the panel slid away, and then vanished. Switching to another machine from the panel's **Machines** hides the old picture at once too; before, it stayed on screen until the new one opened.
- When an agent opens a machine's picture while you type in another program, the picture comes in front and the keyboard stays with your program; before, the picture took it.
- About 300 messages the service shows while it works (a job's steps, its errors and warnings, such as the **Games** error when NVIDIA's files aren't in the machine's Windows) and the progress of **Import folder** on a shared disk in the **Library** were in English with GpuVM in Spanish. They now have Spanish, and a very long message no longer holds the app for half a second while it's translated.
- A double click on the edge of the viewer's side panel didn't bring it back to its usual width: each click saved the width it had.
- When an agent asked to show you a machine while another job ran on it, such as an install, the picture didn't open if the job took more than three minutes. It now opens when the job ends, however long it runs.
- Renaming a machine that had stopped by itself, or whose start had failed, was refused as if it were running. Renaming one that was starting could stop that start; that rename is now refused until the machine is off.
- A machine whose start failed kept the network port that start had already deleted, and a port Windows couldn't delete at a start was left behind. The port is now forgotten once deleted, and one that can't be deleted yet is deleted later, as after a power-off.
- A call an agent made just as it closed its MCP session could still open a new connection to GpuVM after the session ended.
- **open_viewer** checks **waitSeconds** first, and an input tool (**click**, **act**…) checks **screenshotAfter** before the input reaches the machine: a wrong value is answered with an error and changes nothing.
- **restore_point_create** gives in its schema the 60 characters GpuVM allows for a label, so an agent knows the limit before it calls it.
- After an agent withdrew its request to you with **cancel_request**, its next call could also tell it you had handed the machine back, though you never had it.
- After you took control of a machine with a key while its agent worked and gave it back with Ctrl+Alt+Shift+A right away, Windows could keep Ctrl and Alt held down for every program: the next Escape sent the picture behind GpuVM's window, and the keys you typed afterwards became shortcuts. The viewer now lets Windows see those keys go up.

## [1.6.0] - 2026-12-07

### Added
- **Games mode.** A machine that shares the GPU has **Games** in its **Machine** section: it sets up the machine's Windows for games with your PC's NVIDIA GPU, and leaves it as it comes when it's off. Its options, all on to start with:
  - **Straight to the GPU:** games draw and show each frame on the GPU, with no copy to Windows' display first, for more frames and less delay.
  - **Processors always awake:** the machine's processors don't sleep between frames, for about 10 % more frames (it uses more of your PC's processor while the machine is on).
  - **OpenGL and Vulkan:** OpenGL apps draw on the GPU instead of the processor, and Vulkan games start, at your monitor's refresh rate with vertical sync.
  - **DLSS:** games that support NVIDIA DLSS find it.
  - **NVIDIA updates:** NVIDIA's updater can bring newer DLSS versions; off, a firewall rule in the machine blocks it.

  The options that change files in Windows say so, with what they risk (some anti-cheat systems may refuse GpuVM's files). Updating the machine's driver keeps them, and turning games mode off puts NVIDIA's own files back. A change that can't finish leaves the machine as it was. Its command, `Set-GpuVMGames`, only runs from the app.

### Fixed
- A copy of a template made without the GPU (machines for agents, disposable machines) that you gave the GPU had no NVIDIA driver in its Windows, so it had no GPU. A copy that shares the GPU now gets this PC's driver when it's created, unless its template already has the same one. A machine sharing the GPU whose Windows has no driver yet now says so, with **Update driver**.
- A disposable machine was deleted when **Shut down and apply** changed its GPU, or **Shut down and update** its driver: GpuVM took it for one an agent had finished with while it was off. It now stays while it restarts.
- **Deny** or **Allow** on GpuVM's card for an administrator prompt sometimes failed with "Couldn't answer the prompt", and the prompt stayed open: the machine's Windows can take several seconds to show the prompt while its picture is being sent, and the answer came before. The answer now waits until the prompt is there.
- An agent that deleted a machine and then took or made another could ask GpuVM to show it and get no picture: GpuVM still counted the deleted one as the machine it held. It now opens the one the agent holds.

## [1.5.1] - 2026-12-06

### Fixed
- GpuVM's own window took up to a third of a CPU thread and the GPU while you weren't looking at it, which games in your machines felt. Its animations now stop while the window is minimized, in the tray, on another desktop or almost wholly under other windows, and the ones you can't see (further down the page, behind the picture) no longer draw. Nothing looks different.
- A tab of a machine's page or of the Library (**Machine**, **Picture and control**…) sometimes left the page where it was instead of taking you to its section: the glide waited for frames the window wasn't drawing. It now always ends at the section.
- The automatic template update started its temporary copy without checking the free memory, so with a machine on it failed to start ("0x800705AA") once a day, and it could take the memory an agent session was about to use. It now waits, and tries again later, while the copy wouldn't fit in the free memory, while an agent session is at work (it acted in the last 10 minutes or holds a machine) or while a disposable machine is on; the wait is written once to the service's log. It also waits 10 minutes after GpuVM opens instead of 1. `Update-GpuVMTemplate -Name` says how much memory the copy needs instead of failing to start it.
- When Sunshine's setup failed in a template update's temporary copy, the error now says why.
- A mistyped `gpuvm-host` command line is printed to the console and no longer written to the service's log.
- Stopping the GpuVM service always took 5 seconds longer than it needed: it waited for the app's request that follows what agents do, which only ends on its own after 10 seconds. That request now ends as soon as the service starts stopping; jobs still finish.
- While the service was stopping (with a job running that can take minutes), GpuVM said it was **stopped** and offered **Start service**, which did nothing. It now says at once that the service is stopping, in plain words what it waits for ("the template update"), and **Start** turns on once it has really stopped, also in **Settings → Service**. When the service starts with GpuVM or with Windows, GpuVM no longer waits 30 seconds before saying so, and starts it again once it has stopped.

## [1.5.0] - 2026-12-02

### Changed
- **Full colour.** The picture streams in 4:4:4: coloured text, thin lines and small details keep their colour (with 4:2:0, a 1-pixel red line came out pinkish grey). Where this PC's GPU can't decode it, or the machine has no GPU, the picture stays 4:2:0. The default bitrate doubles for it, within this PC.
- Recordings and last-30-second clips are saved as H.264, which any player opens, without Microsoft's HEVC extension: at 60 fps while recording, or at the picture's own rate after you stop (**Settings → Captures → Recordings**). Screenshots keep the full colour. The **HEVC videos** setting is gone.

### Fixed
- After a while streaming, a machine slowed down (the picture dropping from 180 to 60-100 frames a second) and showed black or grey wedges for a frame, mostly with a video playing. NVIDIA's driver doesn't count a machine's work when it picks the GPU's speed, so it lowered it to ~210 MHz and the machine couldn't draw in time. The viewer now keeps the GPU at full speed while it streams, and the capture in the machine waits for frames Windows hasn't finished drawing also when they are cleared to an opaque colour.
- With the mouse **For games**, **Ctrl+Alt+Shift+C** did nothing and the pointer stayed inside the viewer; it now frees the mouse, like **Ctrl+Alt+Shift+Z**.
- A template made from a machine that had been opened kept that machine's streaming certificate, so its copies (agent machines included) were refused when opened ("showed another certificate") and updating the template failed. Each copy now keeps its own certificate.

## [1.4.0] - 2026-12-01

### Added
- **Two screens.** A machine's **Monitors** option checks the monitors it shows a screen on, up to two, with the main one starred. With two, the machine gets a second screen beside the first, laid out like your monitors, each one full screen on its own monitor and in front of that monitor's windows. The pointer moves between them and the click that brings the other one to the front reaches the machine. The second screen runs at its monitor's refresh rate and the main one keeps the sound and the gamepads; **Ctrl+Alt+Shift+Q** in either one closes both. A second Sunshine in the machine streams the second screen, on ports 100 above the main ones and reachable only from this PC's viewer of that machine. `Set-GpuVMStreamingClient -SecondMonitor` picks the monitor (`none` for one screen).

### Changed
- **Monitors** replaces **Open on**: one picker for the monitors and the main one.
- In light mode the chosen option of a selector is a white pill on a soft track, in the app and on the website.

### Fixed
- In full screen with more than one monitor, the PC's pointer could leave the picture for the other monitor while the machine's pointer stayed at the edge, and a click there went to the other monitor. The pointer now stays on the picture while the viewer is in front, also with **For games**; **Ctrl+Alt+Shift+Z** or switching windows frees it.
- When Windows stopped the machine's virtual display (code 43, sometimes after the display restarts for a new screen count or refresh rate), the machine opened on another display or with a black picture. Opening it now starts the virtual display again.

## [1.3.1] - 2026-11-30

### Fixed
- Creating a machine from a Windows ISO that wasn't prepared yet failed with **bcdboot failed (code 3)**: on a PC with Windows' 2023 boot updates, bcdboot looked for boot files the image doesn't have. It now writes the image's own boot files (offline servicing, through a temporary drive letter), and a bcdboot failure shows its own message.

## [1.3.0] - 2026-11-30

### Added
- **Password lock per machine.** **Machine → Lock with a password** moves a machine into its own encrypted disk on this PC: a VHDX with one BitLocker volume (XTS-AES-256) whose key comes from your password through Argon2id. Its disk, restore points, captures and settings are inside; only the password or its 48-digit recovery key, shown once when you lock it, opens it. It needs Windows Pro, Enterprise or Education, which have BitLocker; on Home the option says so and stays off. The password needs at least 8 characters, with a strength meter.
- **Locks on its own.** A machine with a lock shuts down and locks when it is turned off, when GpuVM quits, when the GpuVM service starts or stops, when you lock your Windows session or sign out (another person's session or switching users doesn't lock the machines you opened), when the PC goes to sleep, and after a time nobody uses it (**Settings → Machines → Lock after inactivity**, 30 minutes by default; a machine left unlocked and off locks after 15 minutes even with it set to **Never**).
- **A locked machine shows nothing.** Only its name and icon show, in the sidebar, Home and its own page, where you unlock it with the password or the recovery key. Every command on it is refused, from the app, the console, an agent or MCP alike, and only the app's window can unlock it, put a lock on it, change its password or remove the lock. Wrong tries make the next one wait longer each time (1 s, 2 s, 4 s… up to 15 minutes), also after a restart.
- **Unlocked, it works as before**, restore points included. **Lock now** (or **Shut down and lock** while it runs), **Change password** (with the current one or the recovery key) and **Remove the lock** (with the machine off) are in its **Machine** section, which also says what stays outside the encryption: its shared disks and the files you accept into Downloads.
- **Captures stay in the vault.** Screenshots, recordings and agent session recordings of a machine with a lock are kept inside its encrypted disk, never in Pictures or Videos. The machine page's **Captures** card lists them while it is unlocked and exports each one to a folder you pick; the copy is marked as coming from another machine and never replaces a file already there. Before it moves in, a capture is written unencrypted for a moment in the viewer's folder under AppData and then deleted without being overwritten, and in the first 10 seconds after a lock is put on a machine a capture may still land in Pictures or Videos.
- **Wipe free space after locking.** The old files a machine leaves behind when it moves into its vault are deleted but not overwritten; an optional **Wipe free space** step (three passes over the drive's free space) overwrites them. Machines can't start while it runs.
- A locked machine can be deleted from its page only together with its disk, after the administrator confirmation; what was inside is lost for good.
- **The GPU, per machine.** A **GPU** option in each machine's **Machine** section and in **Create machine** (also when importing from a file): **Shared with your PC** or **None**. A machine without the GPU starts without it, gets no driver copied in and streams with software encoding. Changing it needs the machine off; **Shut down and apply** does it in one restart together with processors, memory and disk. Agents ask for it only when creating a disposable machine (`create_disposable` takes `gpu`, `false` by default).

### Changed
- **Internet and local network** now reaches the other devices on your network but not this PC.
- A machine gets up to the host's threads minus one (at least two when the host has them); asking for more gives it that many with a warning instead of failing.

### Security
- **Only administrators of this PC reach the GpuVM service.** Any user signed in at the PC could open its pipe; what the service does itself (the lock, agent settings) now also needs an administrator, through UAC or already elevated, as everything else did.
- **An open vault is checked again.** Unlocking a vault that a failed lock or a crash left open asks BitLocker for the password too, instead of opening it with any answer.
- **Disposable machines and machines for agents start without your PC's GPU.** Sharing the GPU lets a machine talk to the host's graphics kernel and driver, so they get basic graphics unless you choose it. Your own machines, existing ones included, keep it. Only the app's window can give the GPU to an existing machine, not the console, an agent or MCP.
- **No GPU without the July 2026 fix.** No machine gets the GPU unless Windows has the security update for the GPU-PV escape (CVE-2026-50382), checked against the fixed revision Microsoft lists for each build (19045.7548 for Windows 10 22H2, 26100.8875 for Windows 11 24H2…). A build whose fix GpuVM doesn't know, or a version it can't read, gets none either; the option says why.
- **Each template copy has its own Windows password.** A new copy gets a random 32-character password as soon as its Windows is ready, from the GpuVM service even with the app closed, so a copy that is taken over can't sign in to its siblings. GpuVM's agent changes it inside Windows with the old one, moves the automatic sign-in to it (in LSA's protected storage, never in plain text) and the host keeps it sealed with DPAPI. The **Windows** section shows and copies it (the copy is private and emptied after 30 seconds), gives a running machine a **New password** and saves one you changed inside the machine after checking it. Copies made before keep the template's password; the row marks every machine that shares one, the template's source included. Only the app can read or change it: the console, agents and MCP are refused, it never reaches a log, and the buffers that carry it are zeroed.
- An older agent in a machine is updated before the machine starts.
- **Machines can't reach this PC.** Windows Filtering Platform filters on GpuVM's adapters make the host accept nothing from an isolated machine and open only Sunshine's ports on it, so a file share, WebDAV or remote-management path never sends your credentials to a machine. On the local-network mode the host accepts only the machine's DHCP and DNS, and a connection the machine makes to this PC's own addresses on the network (which Windows' sharing turns back toward the host) is refused too. The filters sit above other providers' rules, a VPN client's included, and GpuVM's adapters lose IPv6, file sharing and NetBIOS.
- **Isolated machines reach only the internet's default route.** The relay serves only running isolated GpuVM machines and refuses any destination the PC doesn't reach through its default route, so a split-tunnel VPN's networks stay out of reach.
- **Isolated machines can't reach this network's public address.** A router with port forwards and NAT hairpin sent a connection to its own internet address back into your network; the relay now learns that address and refuses it like the PC's own. It asks the router first (NAT-PMP, PCP, UPnP); without an answer, it pings each new destination with a limited hop count, so only one the router forwards outside is allowed; STUN is the last resort. It follows network changes, and each network adapter is measured on its own.
- **A person's locked machine is no machine to an agent.** Every agent tool now answers about it as about a name that doesn't exist, instead of some of them saying it is locked; locked machines for agents are still listed as locked.
- Paths written with 8.3 short names (`ABCDEF~1`) are written out long before the protected-folder checks, so a short name can't slip past them.
- **Each machine's viewer runs in its own AppContainer.** A machine's streams and pairing run sandboxed: its viewer can't read your files or registry, nor another machine's viewer folder (saved host, captures, logs), and its network filters let it reach only Sunshine on its own machine, never another machine, this PC, your network or the internet. A machine's sandbox follows it when it is renamed and goes when it is deleted; the sandbox all viewers shared before is removed, each machine keeping its own saved host from it so it doesn't pair again, and any capture left in it is moved to a `recovered` folder in GpuVM's Pictures or Videos folder. Each machine gets its own pairing identity, kept with DPAPI by the service, so a viewer taken over by one machine holds nothing of the others. Its process can't be read or changed by other programs running at Low integrity. Files dragged from your PC onto the picture still arrive: GpuVM notices the drag itself, since the sandboxed viewer can't.
- **Guest disks are handled without following links.** Driver sync, templates, export, shared-disk imports and agent installs open a machine's files by handle and refuse links and junctions it could have planted to redirect GpuVM's work to this PC's folders. Starting or turning a machine off no longer mounts its disk, and offline checks attach it read-only first. Registry hives over 128 MB and malformed index lists are refused.
- **Agents and guest text.** A file an agent delivers is saved only at the exact size you approved; its extension always shows whole, programs, scripts, shortcuts, installers and macro Office files get a warning, and an agent's own words are set apart from what GpuVM states. Every text that comes from a machine is cleaned of invisible and direction-changing characters before it is shown or logged. The agent handshake has a single 10-second deadline.
- Requests to a machine's Sunshine never send Windows credentials and refuse oversized answers; each template copy gets its own Sunshine web login; Windows' answer file, which holds the password, is deleted everywhere it was copied; a capture whose internet mark can't be written is dropped.

### Fixed
- Turning off or destroying an isolated machine no longer cuts this PC's wired connection for a few seconds. Deleting the machine's network made some Ethernet adapters (an Intel I219-V here) restart about 6 s later; isolated networks are now kept and reused by the next isolated machine, reset for it (filters, address, the host's neighbour cache, viewer permits). Up to four unused ones are kept; one whose range a VPN or another network starts using is removed at once.
- Removing a disposable machine from the app no longer fails with "couldn't create the isolated networks' lock".
- The viewer pairs again when Sunshine no longer lists it (for example after unpairing it in Sunshine's page), and a client list that can't be read stops instead of guessing.
- The viewer no longer crashes as it closes (for example when a machine shuts down while it is open) once it has seen a gamepad: in its sandbox it reads gamepads through Windows.Gaming.Input directly instead of XInput.
- Files sent to a machine whose names hold characters outside ASCII arrive with their names intact; Windows' `tar` used to skip them.
- A path given with 8.3 short names is accepted as the same place instead of being refused as a link; a junction is still refused.
- The **Library** counts a machine with a lock by the size of its vault, locked or not, and the storage overview adds it up.
- The **Lock after inactivity** slider shows the stored value, also one between its stops (1 minute no longer shows as **Never**), and every stop stays selectable.

## [1.2.0] - 2026-11-29

### Highlights
- **GpuVM no longer uses Hyper-V.** Every machine runs on Windows' Host Compute Service, on every edition, Home included, and only needs Virtual Machine Platform (GpuVM turns it on). Network isolation is always the machine's own network with GpuVM's relay.
- **GpuVM no longer needs PowerShell.** Everything the app, the console and the agents ask for runs in GpuVM's service, so nothing GpuVM does starts PowerShell (about 190 MB and 1.4 s just to start it). The installer doesn't carry PowerShell 7 or the PowerShell module any more: it went from 125.6 MB to 47.8 MB, and the installed app takes about 250 MB less. Updating removes the copies an older version installed.
- **Machines made with Hyper-V move to GpuVM's engine by themselves** when the app opens: the same disk, restore points, settings and saved password. A machine that is on in Hyper-V waits until you shut it down there; its shared disks need to be connected again. New command: `Move-GpuVMHyperVMachine`.
- **What only Hyper-V had, on every machine.** Restore points, renaming, pausing, shared disks, sending files, and compacted disks when exporting or making templates.
- **Administrator prompts are answered in the machine's picture.** Windows' administrator prompt shows in the picture, so GpuVM no longer drops its own dock over it: answer it there with the mouse or keyboard. A machine whose picture isn't on screen still gets GpuVM's card with Allow and Deny, and so does notices-only mode after quitting. AI agents still can't answer them.
- **The console is `gpuvm`** (`gpuvm.exe` in GpuVM's folder, with `gpuvm.com` so a terminal waits for its answer). It has the commands `gpuvm.ps1` had (`check`, `list`, `new`, `set`, `remove`, `rename`, `repair`, `sync-driver`, `profiles`) plus `templates`, `start`, `shutdown`, `turn-off`, `restart` and `call` for any command the app sends, and it talks to the GpuVM service like the app. A first value without a parameter is the machine's name (the profile for `check`), `null` means none, and numbers can be written as plain text (`-ApprovalTimeoutSec 60`). An unknown command answers with an error and exit code 2 instead of opening the app, and redirected JSON (`gpuvm list -Json > machines.json`) keeps accents and symbols intact as `\u` escapes.

### Faster
- **The app opens without starting PowerShell.** GpuVM's service answers the app's queries itself (the machines and their usage, the home screen, profiles, templates, disks, ISOs, monitors, administrator prompts): 0–15 ms each instead of 3–1100 ms (this PC's information: 1 ms instead of 1.1 s), and a request with a wrong value is refused in 0–2 ms instead of 3–400 ms. Turning machines on and off, restore points, settings, shared disks, creating, exporting and importing machines, templates, catalog apps, files, the clipboard, the driver sync, the viewer's preparation and pairing, and installing GpuVM's agent with winget all run in the service too.
- **A machine starts in 0.8 s** (median; 9 starts in 10 within 1.8 s), now that no start falls into Windows' automatic repair (see Fixed).
- **Templates and shared disks.** A copy of a template is made in 0.7 s instead of 5.3 s, and making a template took 16 s instead of 173 s in the best round measured (it varies from round to round). A new 20 GB shared disk is ready in 0.75 s instead of 7.3 s, and filling it in 0.5 s instead of 3.6 s.
- **Opening a machine.** From off to connected in 58.5 s instead of 65.7 s; a machine that is already on in 13.7 s instead of 17.2 s, and opening it again takes about 3 s. Pairing the viewer takes about 5 s (it took 7.9 s).
- **Inside a running machine.** Installing an app (7-Zip) takes 4.8 s instead of 10 s, and sending 300 MB from your PC 19.2 s instead of 27.8 s.
- **A new machine reads the GPU driver's files without WMI.** The list of files copied into it comes from the driver's own install queue: the same 53 files WMI gave, in about 14 s instead of 28 s. An ISO you already have open in Explorer is used where it is.

### Security
- **The console can't answer for you.** `gpuvm call` can no longer answer agents' requests and offered files, administrator prompts, change the agents' settings or choose which machines agents use: those stay in the app.
- **The administrator confirmation shows what it deletes** (the machine, disk, template or restore point) and approves only when you say Yes.
- **GpuVM's elevated work no longer takes Windows' folders from your environment.** A program without administrator rights could set `SystemRoot` or `ProgramData` in your user variables and send GpuVM's administrator work to its own folders. Windows' folders now come from Windows, the worker gets Windows' own variables, and every Windows program it runs is started by its full path.
- **The data folder is protected before it is used.** `%ProgramData%\GpuVM` is made for administrators only; a folder a user made there first, or a link, is moved aside and never read. Downloads are named only by the list installed with GpuVM, so a planted list can't write a file anywhere.
- **The agent is installed without loading the machine's registry on your PC.** GpuVM reads and changes the machine's Windows registry (its SYSTEM hive, with its transaction logs) in its own process, so whatever the machine wrote is never parsed by your PC's registry. This matters most when importing a machine from a file.
- `-Profile` takes only profile names and `-Override` can't move where machines live or name an ISO.
- Moving machines made with Hyper-V runs Windows PowerShell with only Windows' modules.
- Each machine's Sunshine certificate is checked before GpuVM sends its login, Microsoft's packages must chain to Microsoft's roots (revocation checked), the viewer's stream options and new Windows images are checked for anything that could escape, the guest runner's folder is for administrators only, and generated passwords are uniform.

### Fixed
- **A machine no longer stays frozen after being turned off.** After two power-offs soon after Windows started, Windows' boot manager started its automatic repair (Windows RE) instead of Windows, and it waited at a screen GpuVM doesn't show: one start in three looked frozen until turned off again. GpuVM now turns automatic repair off in each machine's boot configuration (checked again after every power-off), so every start boots Windows: 15 of 15 starts after a hard power-off were good.
- **A GPU machine no longer waits two minutes to boot.** While Windows held its GPU (often with another GPU machine running), a machine's start sat for about two minutes before Windows booted. GpuVM now sees that the machine hasn't run after 5 seconds and starts it again; the worst start measured took 12 seconds.
- **A new machine opens the first time even when a deleted one had its address.** Isolated machines reuse addresses, and the viewer took a saved host that once had the address for the new machine: pairing failed with "The viewer didn't ask to pair in time" and opening with "has not been paired". GpuVM now gives the viewer the id of the machine's Sunshine, the viewer only takes the host that answers with that id, and GpuVM pairs again when the viewer lost a machine's pairing.
- Opening a machine for the first time no longer fails with "request failed (WinHTTP error 12152)" when Sunshine drops the connection while pairing: the pairing starts over.
- **Deleting a machine removes it from the viewer too** (its saved host and pinned certificate), and viewers open at the same time no longer undo each other's pairings: each one saves its hosts merged with what the others wrote (GpuVM viewer built from gpuvm-viewer `v6.2.0+gpuvm`, with `forget`).
- **Going Home from the picture shows GpuVM, and the picture stays hidden.** Ctrl+Alt+Shift+H could leave whichever program was under the picture in front instead of GpuVM, and an agent asking to show a picture that was already on screen covered it with GpuVM for a moment and brought it back half a second later, even after you had gone Home (so an administrator prompt in it never reached GpuVM's card).
- Installing GpuVM's agent in a new machine no longer fails now and then with "Unable to remove the file to be replaced": when another program (an antivirus scan) is still reading one of GpuVM's files, GpuVM tries again for a moment instead of giving up.
- The temporary copy a template update works in (`<template>-update`) no longer shows among your machines while the update runs.
- An agent's `destroy` no longer answers "Not allowed" for a disposable copy that deleted itself as soon as it was turned off.
- **A machine no longer loses its agent after the service has run for an hour.** Installing GpuVM's agent in a machine (every agent copy gets it) left its registration without the mark of GpuVM's engine, and the hourly clean-up took such registrations for leftovers of Hyper-V machines: an agent working in a copy older than 10 minutes was then told the machine didn't exist.
- **Copies of a template no longer start out saying their antivirus protection is out of date.** Updating a template (and making one from a machine that is on) now brings Microsoft Defender's definitions up to date inside it while it has internet, so its copies (isolated ones can't update) begin with current ones. Without internet the template keeps the ones it had, with a warning; Defender is never turned off.
- Opening a machine no longer fails while Windows' Explorer restarts: GpuVM waits for it a moment and otherwise starts the viewer through a one-off "Limited" scheduled task for you.
- Making a machine an agent machine no longer stops halfway: the installer inside it no longer restarts the agent it is talking through.
- Folders GpuVM writes into a machine's Windows before it starts are owned by its Administrators (the agent's installer refused them).
- The app's **Restart now** (after turning on Virtual Machine Platform) works: its module command wasn't exported.
- An isolated machine whose name is longer than nine letters didn't start ("no host adapter"): Windows cuts the adapter's name at 15 characters.
- When an agent shut its machine down, the "Recording saved" notice flashed for a moment as the viewer closed; it no longer shows when the viewer closes with it.
- An imported machine shows the date it was exported (it was always empty).
- Rebuilding a lost machine state (`gpuvm repair`) writes it in the machine's own folder; it went one folder up, where no machine reads it.
- Deleting what a disposable machine left behind no longer fails when a disk is still in its folder.
- Deleting a restore point whose next disk was still in use failed after the merge and kept the point listed, so going back to it gave a later state; the point is now removed and the disk in use stays as an empty layer.
- Starting a machine that is still installing Windows from an ISO no longer waits 5 s for a boot configuration it doesn't have yet (40 ms now), and deleting a machine that is on no longer checks the boot configuration of the disk it is about to delete. Going back to a restore point checks it again at the next start.
- Copying a folder into a shared disk right after it leaves its machine waits for the disk's partition instead of failing with "has no data partition", and `C:` alone is refused as a whole drive.
- Opening a machine or listing templates no longer fails on a folder or layer name with accents.
- A template update whose temporary copy couldn't be marked deletes it, instead of blocking every later update of that template.
- `Remove-GpuVMDisposable -Name` fails when the Host Compute Service doesn't answer, instead of answering as if there were nothing to delete.
- Deleting a prepared Windows notices when a new machine is still copying it.
- A component whose published hash is written in capitals is no longer downloaded again every time.
- A machine without a display whose power cycle failed unexpectedly no longer stays "being repaired" for good.
- A command GpuVM runs inside a machine that prints more than 1 MB no longer waits until its time runs out, and its answer still comes back after a lot of other output (GpuVM's agent 0.5.1).
- The app's id no longer carries a personal name; saved preferences are copied over the first time.
- **GpuVM's Sunshine no longer crashes every time it stops** (event 1000, 0xc0000409, and a Windows error report each time Sunshine restarted or the machine shut down): in a GPU-P machine the NVIDIA driver refuses to save Sunshine's settings, and Sunshine retried that restore while closing, after its log was gone (gpuvm-sunshine `2c235528`).
- The first open of a new machine no longer fails when Sunshine's web server, in its first seconds, closes a connection without an answer: GpuVM asks again, and errors name the request that failed.
- The viewer and Sunshine GpuVM bundles are pinned in `streaming/forks.json` (version and SHA-256 of each file); building the app stops with a clear message when the copies in `viewer\` or `sunshine\` aren't those builds. Each fork's `gpuvm\publish.ps1` updates its entry.

### Removed
- The Hyper-V backend, the Hyper-V console, the Default Switch and the port rules.
- PowerShell 7 and GpuVM's PowerShell module: `gpuvm.ps1`, the module's cmdlets (`Get-GpuVM` and the rest), `Update-GpuVMComponent` and the lab commands. The console `gpuvm` takes their place.
- The profile options only Hyper-V used (CPU reserve and weight, threads per core, switch, TPM, MMIO).
- The **GPU for the VM** percentage, from the app and from profiles (`gpu.allocationPercent`): every machine shares the whole GPU with your PC, and the share had no effect.

## [1.1.0] - 2026-11-24

### Added
- **Every edition of Windows 10 and 11, Home included.** Where Windows has Hyper-V, GpuVM keeps using it; elsewhere it runs machines through Windows' Host Compute Service, which only needs the optional feature Virtual Machine Platform (the one WSL 2 uses). The GPU is shared the same way and the stream is as smooth as on Hyper-V. Machines are controlled through GpuVM's own agent, installed into the machine's disk before its first boot.
- **Turn on Virtual Machine Platform from the app.** On a PC without Hyper-V where it is off, GpuVM shows a screen with **Turn on**, then **Restart now**, since Windows finishes it at the next start. New module commands: `Get-GpuVMPlatform`, `Enable-GpuVMPlatform`, `Restart-GpuVMHost`.
- **Network isolation without Hyper-V.** An isolated machine (the default, always for agent machines) gets its own network whose only other member is your PC, locked by filters on your PC, and reaches the internet only through GpuVM's relay, which opens connections to public addresses only. It can't reach your local network, your PC's services or your other machines, even as administrator inside it, and its internet runs at the speed of the normal network, TCP and UDP.
- **Administrator prompts on machines without Hyper-V.** The UAC prompt shows over the picture and is answered there, as on Hyper-V.

### Changed
- GpuVM's agent 0.5.0: it sets up the isolated network and its relay (with Wintun 0.14.1 by WireGuard LLC, shipped with it) and reads and writes the items the UAC prompt uses.
- Texts no longer assume Hyper-V, and the **View Hyper-V console** menu item only shows for machines that run on Hyper-V.

### Fixed
- Renaming a machine whose disk Hyper-V can't read no longer stops with an error about `ParentPath`.
- Opening a machine that is deleted or turned off meanwhile stops at once instead of waiting up to 15 minutes, which also kept the service from stopping.
- Updating an agent template no longer fails with the agent's file in use.

## [1.0.0] - 2026-11-23

### Added
- **AI agents can use your machines.** GpuVM is an MCP server (`gpuvm.exe --mcp`): Claude Code, or any MCP client, creates a disposable Windows machine from an agent template or takes one of yours, and works in it with screenshots, clicks, keys, drags, UI Automation, commands and files while you watch. Agents work as a standard Windows user of their own (`agent`), never as administrator; what matters is asked of you in GpuVM, not in the chat: administrator rights, network, files entering the machine, going back to a restore point. UAC prompts, the lock screen, passwords and payments are always yours (`request_human`). Every agent session is recorded.
- **Watch your agent work.** Over the machine's picture, the agent's cursor moves with its name, each click leaves a ring, drags draw their stroke and the keys it presses show for a moment. The status notch says what it is doing in its own words ("Claude Code · Drawing the moon"), or plainly ("Running a command", "Thinking…"), with **Take control** beside it.
- **Take control at any time.** A click, or a key with the picture in front, pauses the agent until you press **Return to agent**; moving the mouse over the picture never does, so you can cross it to answer something in another window. While the agent works, nothing you do over the picture reaches the machine until you take control. **Settings → Agents** can leave it to the button only.
- **Agents section and agent history.** Connected agents with what they are doing and their last steps, the requests waiting for you, the files they deliver, and the **History** of every session: which agent, on which machines, when, how long, how many actions, commands, approvals and files, whether you took control, and its recording. Each machine's page shows its own.
- **Connect Claude Code in one click.** **Agents → Connect** adds GpuVM to Claude Code and lets its tools run without Claude Code asking for every step; GpuVM keeps asking for what matters, in its own dock.
- **Deliveries from a machine.** An agent leaves files in the machine's **Outbox** and offers them; they reach your PC (Downloads\GpuVM) only if you accept them, copied with your own permissions and marked as coming from the internet.
- **Drop files onto a machine and share the clipboard.** Drop files or folders on the picture to copy them into the machine's **Received** folder (1 GB in about 25 seconds), send what is selected in a machine's Explorer to another machine, and keep the last 8 copies in the **Clipboard** widget (only in memory; password managers' private copies are skipped).
- **Screenshots, recordings and the last 30 seconds.** The **Capture** widget and Ctrl+Alt+Shift+P / R / B take a screenshot, record, or save the last 30 seconds, without re-encoding and at no measurable cost to the stream. Files go to Pictures and Videos\GpuVM\<machine>.
- **Restore points, disposable machines, export and import.** Save a restore point of a machine and go back to it in about a second (Hyper-V can't checkpoint GPU machines, so GpuVM uses its own); create disposable machines from a template in one click, deleted when they shut down; export a machine to a single `.gpuvm` file and import it on another PC. Templates and exports are compacted.
- **Administrator prompts in GpuVM.** A machine's UAC prompt drops from the top of its picture to be answered there, in about a third of a second. After quitting GpuVM with machines left on, a tiny notices-only mode keeps showing them.
- **One place for status notices.** Recording, saved captures, you took control, an agent paused or working: one notch at the bottom of the picture, or where you put it in **Settings → Appearance**.
- **Agents can look while a command runs.** `run` takes `background: true`: it answers at once with a run id, the agent keeps taking screenshots and acting while the command works, and the new `run_result` tool gives the exit code and output. Inside the machine, screenshots, input, UI Automation and each command now run side by side, so a screenshot never waits behind any of them, and input actions always arrive in the order they were sent.
- **`delayMs` on screenshots and input.** `screenshot` waits that long before capturing; `click`, `type`, `key`, `scroll`, `drag` and `act` wait after acting, before answering and before `screenshotAfter` (up to 10 seconds). Agents no longer need a `run` of `Start-Sleep` just to wait for a window.
- **Agents can draw.** An agent's `drag` also follows a `path` of points, or several `strokes` that are each pressed and released on their own (a circle, a spiral and a star in one call), with the `button` and the time it takes (`durationMs`) of its choice. Moves are added in between so apps like Paint get smooth lines. Agents no longer have to write mouse scripts inside the machine to draw; the person taking control still stops them mid-stroke, with the button released.
- **Diagnostics report.** **Settings → Service → Save report** saves a text file in Downloads with the app's and the service's logs, to look at and attach when reporting a problem. Every error GpuVM shows, or gets back from the service, is now written to the app's log with its time.
- **winget in agent machines.** Agents can install apps with `winget` as their own standard user (`--scope user`), without the Microsoft Store. GpuVM brings App Installer from Microsoft's official release, pinned by its SHA-256 and checked for Microsoft's signature on this PC and again inside the machine, and provisions it for every user. Settings that would weaken winget's checks are locked by policy, and the Microsoft Store source is off, so a `winget` command never stops at its agreement prompt. Agent templates get it with their next update; other agent machines the next time their agent is installed.

### Changed
- **No limit on agent sessions by default.** Sessions used to stop after 500 steps or 60 minutes, shown as "Step 37 of 500"; now they show what they did ("212 actions · 14 min") and **Settings → Agents → Session limit** sets a time limit for whoever wants one.
- **GpuVM's own Sunshine on every machine.** Machines stream with GpuVM's fork of Sunshine ([gpuvm-sunshine](https://github.com/alenj0x1/gpuvm-sunshine)), always as a Windows service, whatever they are used for. With the default **Fast** capture a small helper captures as the signed-in user and passes the frames to the service, so the picture shows where desktop duplication stayed black on the virtual display, and Sunshine's settings and keys are no longer readable by that user. Machines created before get it the next time they are opened; the old setup that ran Sunshine as the user is removed. Agent machines and the rest now work the same way, and agent machines can choose their capture like any other.
- **Recordings of agents' work take 10 to 35 times less space.** The viewer re-encodes them as it records, as H.264 at 30 frames per second and constant quality, instead of keeping the 180 fps stream: about 0.3 to 1 GB per hour of agent work instead of nearly 10 GB. Text and menus stay sharp, every Windows player opens them, and what you see live doesn't change; your own recordings keep the full stream. Needs the updated viewer.
- **Templates stay up to date.** When GpuVM brings a newer Sunshine or agent, its templates get it once, as a layer on top of them, in the background (the app checks when it starts and every hour). Copies of an agent template are ready in under a minute instead of about five; machines already made from a template keep theirs untouched.

### Fixed
- When an agent opens a machine's picture, GpuVM and the picture come up in front of your other windows (without taking the keyboard); before, a full-screen picture could open behind the terminal while the agent was told you saw it.
- An agent's requests (such as using one of your machines) show as a Windows notification that stays on screen until you open or close it, and goes away by itself once answered in GpuVM.
- The agent's request and live view over the picture no longer flash white or black for a moment as they appear.
- The number of waiting requests beside **Agents** uses the app's normal digits.
- Security: Sunshine's capture helper only talks to the helper Sunshine started; updating a template never mounts the temporary copy's disk on your PC (it is cleaned and checked from inside the copy); the viewer starts with Windows' process mitigations (no DLLs it could write or from the network, no injected extensions, forced ASLR, strict handles).
- Updating GpuVM no longer leaves the old service installed when it was slow to stop.
- Opening a fresh copy of an agent template by hand no longer waits up to 15 minutes on "Signing in to Windows".
- An agent's `destroy` no longer reports a failure when GpuVM had already deleted the machine.
- The picture no longer freezes for good when Windows' capture service crashes inside the machine: it comes back by itself in about 2 seconds, instead of staying on the last frame until the machine is reopened.
- No more black bands or black flashes over the picture of a machine (with games, videos, apps opening, anything). Windows sometimes handed GpuVM's capture a frame of the machine's desktop it was still drawing, and the part not drawn yet came out black for one frame: a band, a wedge with stepped edges, or the whole screen. The capture now checks each frame and, when it isn't finished, takes it again once Windows has finished it, usually within a millisecond. Machines get it the next time they are opened. Agents' screenshots do the same (agent 0.4.10), so an agent no longer gets a screenshot with black bands.
- Recordings open in Windows' own player on PCs without Microsoft's HEVC extension: with the codec on automatic, those PCs stream in H.264.
- An agent's screenshot taken right after an action shows that action. Before, a screenshot right after a `drag` (or a click that opens something) often came back without it, and agents took a second screenshot to see it. Screenshots take about 30 ms longer (a `settleMs` the agent can change). Needs agent 0.4.9.
- The status notch, the agent's cursor, its request and the side panel show for every machine, not only the first one after GpuVM starts: a window hidden by GpuVM's own quiet hide stayed hidden for good. The notch's notices (screenshot, recording, last 30 seconds) show again too, and Ctrl+Alt+Shift+G opens the side panel every time.
- No more "GpuVM" bar at the top right when the side panel, the picture or the notch closes, and no pale background behind the notch's rounded corners: GpuVM's windows over the picture have no surface Windows could paint on.
- The notch and the request at the top of the picture stay where they are when the side panel opens; only one the panel would cover moves aside.
- While an agent works, and while you have control, the pointer moves freely over the picture, so the notch's **Take control** and **Return to agent** answer a click without Ctrl+Alt+Shift+Z first. Needs the updated viewer.
- A single click on the picture takes control while an agent works (it took two), and the machine's own cursor no longer shows behind the agent's.
- When an agent opened a machine's picture again after you went Home, GpuVM's window could stay over it, black; the picture now comes in front, and stays in front of GpuVM's window when it is shown inside the window too.
- **Settings → Agents**: a Time to answer or a session limit changed right before going to a machine is saved at once; GpuVM held it back until its window came forward again, and agents kept getting the old value.
- On Windows 10 PCs with two GPUs that can be shared (an integrated one and the graphics card), a machine started while another was on got the integrated GPU and showed no picture: Windows hands each new machine to the GPU with fewer machines. GpuVM now evens that count for a moment with empty machines, so every machine gets the graphics card.
- Windows' banners (a device being set up, OneDrive's offers) no longer show in agent machines, where they took the focus and the agent's keys went to them (agent 0.4.13).
- The picture stays in front of GpuVM when it leaves full screen inside the window (it ended up behind it, leaving the window black), and the notch, the request and the agent's cursor stay above the picture when it comes forward.
- Programs an agent starts with `run` come to the front, as when a person starts them, instead of opening behind the window in front (agent 0.4.12).
- `ui_invoke` works with the ids `ui_tree` lists (they showed as "?" and every invoke failed), and `ui_tree` also lists an open context menu or popup (agent 0.4.12).
- "Allow for this task" lets the next requests of the same kind on the same machine through without asking again.
- A request's Windows notification goes away when the request expires, and notifications left from an earlier run are cleared when GpuVM starts.
- The browser's "Saved info" suggestions no longer cover the buttons of GpuVM's dialogs, a toast never covers an open dialog's buttons, and the space dialog is no longer drawn under the sidebar.
- Template updates retry an hour later when the PC is short of memory, instead of failing.
- The GpuVM service no longer stops answering everything (until restarted) when the app's agent list and an agent's machine list were read at the same moment.
- Renaming a machine that has restore points works every time: renaming it a second time failed ("Failed to modify device 'Virtual Hard Disk'") because its disk was attached in the new folder before its restore points got there.
- A key pressed right after **Return to agent** takes control again when the agent goes on working, instead of being lost; and the notch's buttons stay above the picture, so a click on them never lands on the machine.

## [0.9.0] - 2026-11-18

### Added
- **GpuVM's own viewer.** Machines open inside the app, in GpuVM's viewer (built on Moonlight): the machine's cube moves to the center with the steps while it connects, then the picture fills the window under the title bar. **Home** (in the title bar, the side panel or Ctrl+Alt+Shift+H) zooms out to Home and keeps the machine connected, so opening it again goes straight back to its picture; **Settings → Window** can disconnect it instead. A machine set to full screen goes full screen when its picture is ready, and full screen can be toggled from the panel. Switching machines zooms out of one and brings the other to the center, and waits show tips.
- **Side panel beside the picture.** Ctrl+Alt+Shift+G opens a panel that pushes the picture aside. It is a board of widgets you arrange: machines with their cubes, actions (Home, full screen, stats on the picture, disconnect), the picture's numbers with their history, a clock, a shelf with every machine's figures, the games and the weather. **Edit** adds, removes, moves and resizes them, and the layout is remembered; each widget shows more as it grows. Its edge is dragged to make it wider. The weather stays off until a city is typed, and only the city's name goes to Open-Meteo.
- **Animation smoothness and quality.** **Settings → Appearance** limits the frames per second of the holograms and scenes (15, 30, 60, 120 or as many as the monitor shows) and the resolution they are drawn at (25 to 100 %), leaving more of the GPU to the machines. By default nothing changes.

### Changed
- **The app gives the GPU back to the machines.** The holograms and scenes stop while a machine's picture is shown, inside the app or full screen, and draw at 30 frames per second while GpuVM doesn't have the focus. The cube's screen and scan lines cost less to draw.
- **Lower streaming latency.** NVIDIA machines encode in a single pass, about 1 ms less per frame (input latency from about 13.4 to 11.4 ms on average). Machines already created get it the next time they are opened.
- **Home loads** as the machines' own cubes joined by lines where light travels, instead of a ring.

### Fixed
- Changing the virtual display or the audio sink of a machine that captures with Windows Graphics Capture no longer leaves its streaming host stopped, which made the next open fail.
- Opening a machine whose viewer closed in the meantime opens it again instead of showing a dark screen.
- The Settings card no longer flashes when switching sections, and Home's cards are no longer cut between 1100 and 1300 px wide.

### Security
- **The viewer runs isolated.** It reads what the machine's streaming host sends, so it runs at Low integrity with a restricted token (no administrator rights even when GpuVM runs elevated) inside a job: one process, ended with the app, without switching desktops, logging off, changing system parameters or display modes, or writing the clipboard. It can't write your files or registry, open GpuVM's process or message its windows. The app talks to it over a private pipe only your user can open, with a one-time token, and tracks it by its process handle.
- The viewer's window is used only if it belongs to the viewer's own process, it is brought to the front only right after the app asked for the picture, and one machine opens at a time.
- Each of the app's windows may call only its own commands: the side panel can't touch the service or relaunch GpuVM as administrator.

## [0.8.0] - 2026-11-16

### Added
- **English.** GpuVM speaks English as well as Spanish. **Settings → Appearance → Language** follows Windows (Spanish when Windows is in Spanish, English otherwise) or stays on one; every screen, the tray menu and what the module reports (steps, warnings and errors) switch at once.
- **Reorder by dragging.** Drag a machine in the sidebar to another place, in its space or in another one: the others make room as it passes, and it shows faded where it would land. Spaces are reordered the same way, by dragging their name.
- **New logo.** A GPU chip split in four with one part in color: the share of the GPU each machine gets. It is the app icon, the installer's and the one in the sidebar.
- **Accent color.** **Settings** lets you pick the accent (blue, violet, teal, green or amber), shown as half light, half dark; the light/dark switch moved there too.
- **Choose the Windows user name** when creating a machine (it was always `gpuvm`), with the names Windows reserves rejected as you type.
- **New template from the Library.** Pick the machine whose Windows it saves and name it, as from the machine's own menu.
- **Personalize a machine.** A new **Customize** section decorates its cube: its own color for the hologram, the lightning and its icon (the accent if none is picked); an LED sign whose text runs around the glass, in amber, red, green, white or the machine's color, optionally with its GPU and processor use; stickers for the glass (GpuVM, star, lightning, heart, cat, dog, spider, ghost, rocket, fire, gem, moon, controller, or an image of your own); and figures of toy bricks that stand on top, drawn on the GPU (lucky cat, plant, duck, robot, cactus, mushrooms, controller, mug, penguin, rocket, bonsai, dog, cat, spider, magic cube, bunny, bear, unicorn, tiger, fawn). **Decorate at random** fills it all in one click, also when creating a machine, which has its own Customize section. Dragging shows the face's cells lit in the accent and things snap to them; the LED sign is dragged up and down too. Drag them onto the cube and around it, hold the right button and drag sideways to turn them (settling every 15°), right-click to resize, duplicate or remove them, or pick and remove them from the list of what the machine has. Several can be picked at once (Shift or Ctrl and click, a box drawn with Shift on empty space, or Ctrl+A) and are moved, turned, duplicated (Ctrl+D) or removed together; the arrows move them one cell at a time. What is picked shows under a soft layer of the accent. Each machine keeps its decoration, also when renamed, and it shows on Home too. With no machines yet, Home shows machines decorated at random, a new one every few seconds.
- **Games in the space of machines.** **Play** over Home's space opens a gallery of games, each on a card where the game itself plays on its own, with its best score. Before playing, a screen shows the game running with the machine and mode you pick (in a team, your other machines fly beside you; changing the machine or the mode sends the ones leaving off and flies the new ones in), the controls drawn as keys and mouse buttons, a few tips and your record. *Overclock*: your machine flies through bricks and rival machines, moving with the keys and aiming with the mouse anywhere; stickers bring weapons (faster, triple, bursts, all around), a shield or a life; taking things down fills a frenzy where everything speeds up and your figures come out huge and go through everything. Shooting and taking things down charge an ability used with the right button (or E): a pulse at first, and cores that drift by swap it for a laser, slow time, clones or a magnet. It starts in the world of the space it is played in and every 40 seconds crosses into another zone (the studio, a motherboard, a world of blocks), and what comes at you is made of that zone: hologram slabs, chips, capacitors and resistors, or bricks and brick figures. You pick the machine you play with (it flies with its color and its figure on top) and a mode: **Solo**, or **Team**, where your other machines fly with you and shoot on their own against a thicker, tougher stream. *Bit a bit*: your machine jumps through the gaps between columns, in the studio (hologram pillars), on a motherboard or among blocks, with bits that count double. Each game and mode keeps its best score. *Stack*: a block slides over the tower and one click drops it; what hangs over falls off and the tower narrows, a drop right on top is a Perfect worth double and three in a row grow the block back. Your machine is the base and its figure rides the top; every 8 floors the tower climbs into another world (blocks, a motherboard, the studio, then space) and gets harder. *Cache*: brick figures rain down and your machine catches them along the floor with the mouse (or A/D); each one that reaches the floor costs a heart. Golden figures are worth five, spiders cost a heart if caught, and stickers bring a clone that catches beside you, a wider catcher, slow time, a magnet, a shield or a heart.
- **Wider cube.** On a machine's page, drag the edge of the cube's panel to make it wider (it never squeezes the options, and it is remembered).
- **Rename a machine.** **Rename** in a machine's menu (when it is off) checks the new name as you type, while the cube beside engraves it on the board's serial plate. The machine is renamed in Hyper-V along with its folder and disk; its settings, Moonlight pairing, shared disks, last opened and the banner design picked for it stay with it. If a step fails, what was already renamed is undone. The module adds `Rename-GpuVM` (`./gpuvm.ps1 rename`).
- **Spaces.** Group machines by what they are for (work, games, AI tests…). Home shows one space at a time, picked from tabs over the stage that scroll with the wheel, with only its machines; the sidebar lists the machines under their space; a new machine goes into the space it is created from; a machine's **Customize** section moves it to another space, or to a new one. Machines can also be dragged from the sidebar or from Home's cards onto another space, and glide to their new place. A space with no machines offers a **New machine** card and the machines of other spaces to bring in.
- **Worlds for the spaces.** Each space has its world: **Motherboard** (chips, capacitors, connectors, traces with data running in the accent, and the space's and machine's names printed on the board by its socket) or **Blocks** (a baseplate of studs with paths, a pond, trees, houses and the brick figures, by day, in the evening, at night or following the clock), or the plain **Studio**. The world turns and zooms with the cube, covers the whole view, has a light that shades every piece and casts shadows (the machines' too) and the hologram lights the floor under each machine. Among blocks, the machine itself is built of bricks, its lightning is a chain of small blocks and its screen a mosaic of tiles with a landscape of the same time of day.
- **Fixed views while customizing.** A panel on the cube shows it from the front, either side, the back or the top and keeps it still there.
- **Copy, cut and paste decorations.** Ctrl+C, Ctrl+X and Ctrl+V (also in the right-click menu) copy stickers and figures, also from one machine to another.
- **Smaller touches.** Switching to another machine keeps the same section and place on its page; Home's row of machines moves by dragging it; dragging with the wheel pressed moves the cube around; selected text takes the accent color; folding the sidebar closes the room of the space names so the machines slide up together.

### Changed
- **A new interface.**
  - Dark theme in neutral graphite grays, no blue tint; the sidebar and the title bar are one surface and the content sits on it with a rounded corner. Home, Library and Settings live in the sidebar; drag its edge to resize it, and click the line on the edge (or drag it narrow) to fold it.
  - Each machine's icon shows the logo's four cells with its own part in its color. Its banner is a scene of chips that moves with the GPU, flickers with the processor and fills with memory; **Another banner** in its menu switches between three.
  - Beside a machine's options, always in view, the machine is a hologram inside a glass cube: motherboard, processor (one cell per thread), memory (one module per 4 GB), graphics card (its GPU share as a strip of lights) and disk, the apps floating around and its screen projected above. Lightning reaches each piece as often as it works; what the cleanup keeps out bounces off the glass. Drag to turn it any way, scroll to zoom, double-click to go back. It follows what you change before saving: the camera closes in on the piece you change and then eases back, and a profile that changes several at once runs through them while the hologram rebuilds. Creating a machine shows the same cube, built as you choose.
  - The cube shares its space with your other machines, drawn small under it; left alone for a while, the machine floats and then joins them as a constellation, and coming back to it brings it to the front. Opening another machine continues the same space: the one you were looking at goes back among the others and the new one comes forward. Every app gets its place inside the cube, however many there are.
  - The board has a serial plate with the machine's name; typing the name when creating a machine takes the camera there while it is engraved letter by letter.
  - The machine's header and its usage strip are one panel; its Windows, GPU and profile (by its name, Balanced) show as small labeled pieces.
  - Switching machines is quick, like a cut: the camera whips around while they trade places.
  - The logo's colored part follows the accent color.
  - A machine's page is one page with a bar that marks the section in view (machine, picture and control, Windows). Processor, memory, GPU and uptime sit in one strip with their last five minutes as small charts.
  - Options are rows with an icon and a line that explains them. Sliders show their scale and what is left for the PC; lists and the monitor choice use the app's own drop-down.
  - Frame rates are offered for the monitor the machine opens on (its own rate, the ones that keep even with it and the ones that may stutter), plus a custom value.
  - **Use type** heads its group and sets the frame rate, V-Sync, frame pacing and mouse under it; changing one by hand switches it to **Custom**.
  - Windows cleanup lists everything Windows comes with (tracking, ads, Bing, Copilot, preinstalled apps, OneDrive, widgets, background services) each saying what it does now or, when the chosen level removes it, how Windows ends up without it, next to a scene where those pieces stop reaching Windows.
  - Apps: the catalog by category as tiles or a list on the left, with installed apps marked; the search and this machine's apps on the right.
  - Shared disks say what they are for.
  - Home opens on the space of machines: the one in use (or the last one opened) in its cube with the others beside it, and next to it its processor, memory and GPU use, the free memory and its actions. Below, every other machine with its action, the Library at a glance with **Create machine**, and what needs attention.
  - The Library is one page with all its sections. At the top, where GpuVM's space on the drive goes (machine disks, templates, shared disks and ISOs, each in its color) and how much is free. Profiles are cards with a small cube of what they give, the grid grows with however many there are, and its last card creates a new one. Templates, shared disks, machine disks and ISOs are cards the same way, each with a drawing of what it is (a template's Windows, a disk filled as far as it is used, an install disc). Editing a profile shows the machine it makes beside the form.
  - Settings: the sections on the left (Appearance, Window, Machines, Service) switch what is shown in the middle, with a live preview of the theme and accent on the right.
  - Notices (a driver to update, apps missing) sit on the card surface with only their icon in the warning color.
  - Home fits the window without scrolling, and the Library opens at the top. On Home, drag the lines between its parts to resize them (the stage and the row under it, the stage's panel, the machines, the Library and the notices; double-click one to reset it); the row of machines scrolls sideways when there are many. Cards glide to their new places when the window changes size or one comes or goes.
  - In the sidebar, a running machine shows a tiny chart of its last minute: processor, memory and GPU in their colors.
  - Many machines stay smooth: scenes out of view don't draw, and Home redraws only the cards that changed.
  - With no machines, Home shows an empty machine in the cube with what the Library has ready and **Create machine**; an empty Library shows, in each section, the card to add the first one.
  - Creating a machine is one large dialog: sections on the left, a summary always in view on the right. A profile fills everything in, and what you change can be saved as a new profile.
- **Disk sizes count the room other machines are promised.** A dynamic disk grows up to its size as the machine writes, so the free space on the drive was not the real limit: several machines could be given more than the drive can hold. Creating a machine, a profile's **Disk** slider and the machine's **Disk** option now stop at what fits once every machine's disk on that drive is full, keeping 20 GB for Windows. The **Disk** option shows a bar with this machine's disk, the room reserved for the others and what would be left. `Get-GpuVMHostInfo` reports it as `disk` and `Get-GpuVMOverview` as `options.diskBudget`.
- **The world of blocks stays smooth with the camera low.** The baseplate's studs are drawn on the GPU in one go (thousands of them near the ground), so turning the camera close to the floor no longer stutters.
- **Drag the cube's edge all the way.** On a machine's page the line between the options and the cube goes from edge to edge: at the right the cube folds into a rail, at the left it takes the whole width; double-click puts it back. A narrow options column puts each control under its text.
- **Section tabs glide** to their section in the Library and on a machine's page, and stop just under the bar.
- **A cleaner light theme.** Secondary text reads better on white, banners show more, hover and selection in lists are a barely gray white, options go without lines between them, what sits under an option uses the card's whole width, machine icons are tones of their own color, tiles and stickers go without a gray edge, and the cube's corners are square.

### Fixed
- **Menus opened inside a dialog show above it.**
- **The name is engraved on the plate again** while you type it when creating a machine, and the rename dialog sits beside the cube instead of under it.

## [0.7.0] - 2026-11-09

### Added
- **Choose the monitor a machine opens on.** **Preferences → Open machines on** sets it for all machines (**Primary**, the default, follows Windows' primary monitor) and each machine's **Options → Open on** can override it. Moonlight has no setting for this, so GpuVM keeps Moonlight's windows on that monitor while it opens; the choice is saved, and an unplugged monitor falls back to the primary one. With the frame rate on **Monitor**, the stream uses that monitor's refresh rate. The module adds `Get-GpuVMMonitor`, `Connect-GpuVM -Monitor` and `Set-GpuVMStreamingClient -Monitor`.
- **Apps already in a machine.** The **Apps** card shows them with a check mark instead of a checkbox, so they can't be chosen again. Clicking one, or right-clicking it, offers **Reinstalar** (Reinstall) and **Desinstalar** (Uninstall), which runs the app's own uninstaller after asking. The module adds `Get-GpuVMInstalledApp`, `Uninstall-GpuVMApp` and `Install-GpuVMApp -Reinstall`; templates and their copies keep the list.

### Fixed
- **Opening from off waits for Windows to sign in.** The display, Sunshine's capture and the sound are prepared once Windows has signed in, with **Iniciando sesión en Windows** on the button meanwhile; before, they failed with warnings and left the picture at the wrong resolution. GpuVM also says when Windows is finishing updates or restarting to finish them.
- **Shutting down says when Windows installs updates.** That can take minutes, and the next start says Windows is finishing them; quitting GpuVM with **Shut them down** remembers it too. The machine's main button is wider so its steps fit.

## [0.6.0] - 2026-11-09

### Added
- **Library → Disks** lists each prepared Windows (**Windows preparado**) with the space it takes, and can delete it after a UAC confirmation. The module adds `Get-GpuVMBase` and `Remove-GpuVMBase`.

### Changed
- Creating a machine takes about 1 minute instead of nearly 3, and the PC no longer slows down meanwhile. Windows is applied once per ISO and edition (about 12.5 GB, kept in the VM folder) and every new machine copies it; the first machine with a new ISO takes about 6 minutes, also without slowing the PC.
- Applying Windows runs at low priority, and the copy paces its own writes so other programs' saves don't stall while it runs.
- Disks are mounted without a drive letter while a machine is created, so no drive appears in File Explorer.
- The list of the GPU driver's files is remembered per driver version, so creating a machine or updating its driver skips about 30 s of searching.
- `max-performance` uses a dynamic disk: a fixed one was not faster inside the VM, and writing its 96 GB at creation took minutes. **Fixed** stays available in custom profiles.

## [0.5.0] - 2026-11-08

### Added
- Gamepads work in the machines: GpuVM installs the virtual gamepad driver (ViGEmBus) in the VM, and a controller on this PC reaches Windows in the VM as an Xbox 360 controller.
- Each machine has a **Tipo de uso** (Use) that tunes Moonlight for what you do in it. **Juegos** (Games), **Películas y video** (Movies and video) or **Trabajo** (Work) set Moonlight's frame rate, V-Sync, frame pacing and mouse for that use; changing any of them by hand shows **Personalizado** (Custom). Library profiles carry it too.
- V-Sync, frame pacing and, under **Avanzado** (Advanced), the mouse (for games, or free as in remote desktop), codec and image quality can be set per machine.
- A machine can stream at your monitor's refresh rate with the **Monitor** frame rate. It is read on every open, and GpuVM adds that rate to the VM's virtual display when it lacks it. At the monitor's own rate V-Sync adds no latency and stutters halve. New machines use it, with V-Sync on.
- When Windows in a machine asks for administrator permission, GpuVM shows a small card over everything, Moonlight included, with the program and its publisher; **Permitir** (Allow) and **Rechazar** (Deny) answer it. Only this PC can answer: a program inside the machine can't approve itself.
- You can choose when the GpuVM service runs, in **Preferences**. **Con GpuVM** (With GpuVM, the default) starts the service when the app opens and stops it when the app quits, once what it was doing is finished; **Con Windows** (With Windows) starts it with Windows; **Manual** starts and stops it only from **Preferences**, which also shows its state.
- If the GpuVM service is stopped or missing, the app says so with a button to start it or repair it.

### Changed
- Opening a machine that is on takes 7-10 s to the picture instead of about 25 s: GpuVM does each preparation once per Windows boot over a single connection, and the **Abrir** (Open) button waits until the picture shows. Clicking it again brings the open Moonlight window to the front instead of opening a second one.
- The default capture is now **Rápida** (fast, Windows.Graphics.Capture): the picture shows about 2.6 s after connecting, where desktop duplication could stay black until something on screen changed, and games in exclusive fullscreen are shown too. **Clásica** (classic, desktop duplication) stays available per machine.
- GpuVM opens without administrator rights, so programs that drive other windows (keyboard, controller or accessibility tools) can drive it too. The new **GpuVM** Windows service does the Hyper-V work with your account's administrator rights.
- Deleting a machine, a disk, a shared disk or a template asks for confirmation in a Windows administrator prompt; if you say no, nothing is deleted.
- GpuVM carries its own PowerShell 7 (7.6.9), so the app no longer needs it installed.
- Choice groups switch to one option per row when the window is narrow, instead of wrapping inside their pill.

### Security
- Only GpuVM's own app, run by an administrator account signed in at the PC, can use the service; other programs and network connections are refused.
- Files and folders a request names (an ISO, a folder to import) are opened first with your own rights, unelevated, and paths that go through a link to another place are refused.

### Fixed
- Opening a machine that is off no longer waits up to 20 minutes for its network address: GpuVM says at once that it is off.
- The memory message says exactly how much free memory the machine needs, including the safety margin.
- A malformed request no longer stops the module's PowerShell process.
- After creating a machine, the app opens it instead of going back to **Inicio** (Home).
- Docs site: the menu button only shows on phones, with one icon (three lines closed, X open) and room next to the language selector; the page outline on the right is narrower.
- Docs site: two-column tables without titles no longer show an empty first row.

## [0.4.1] - 2026-10-28

### Added
- A website at [alenj0x1.github.io/gpuvm](https://alenj0x1.github.io/gpuvm/): the app itself, live and clickable on sample data (Home, a machine, templates, shared disks, clean Windows), the patterns and profiles, what's new in the latest version (read from this changelog) and the install. The documentation moves to [/gpuvm/docs](https://alenj0x1.github.io/gpuvm/docs/).
- Three quick clicks on any machine's pattern switch every pattern to purple, black and blue; three more switch them back.

### Changed
- The machine's header wraps onto two lines in a narrow window instead of squeezing its buttons.

### Fixed
- Choosing an option in a switch inside a form (such as **Desde plantilla** in **Crear máquina**) no longer submits the form and creates the machine.

## [0.4.0] - 2026-10-28

### Added
- **Home.** The app opens on **Inicio** (Home), with your last machine, the free memory and what needs attention. It shows the last machine you opened, ready to open again; how much memory the PC has free, what is using the most, and whether each machine fits; and what needs attention across all of them (a GPU driver out of date, Moonlight not paired, apps waiting, the Windows password missing, little disk space left), each with the button that fixes it.
- **Memory before the click.** A machine that doesn't fit in memory says so before you open it, with how much is missing, and offers to open it with the memory that does fit in one click, on the machine and on Home.
- **Templates.** Save a VM's Windows, with its apps, cleanup level and password, as a read-only base disk (**⋯ → Crear plantilla**). A VM created from it gets a differencing disk that only stores what changes: it is ready in seconds and takes a few GB. Each copy gets its own Sunshine identity (Moonlight pairs with it as a new host) and computer name. A **Plantillas** tab in the library lists them and the machines built on each; one can't be deleted while a machine depends on it (lab 016).
- **Shared disks.** A data disk (a game library, for example) that moves between VMs: create it in the library's **Compartidos** tab, attach or detach it from the VM's **Discos compartidos** card, also while it runs. Inside it gets a drive letter, and a games disk gets `SteamLibrary` added to Steam (GpuVM closes Steam for it and opens it again). **Importar carpeta** copies a folder of this PC into it, such as a Steam library, so games don't download again in the VM (lab 017).
- **Clean Windows.** Choose how clean Windows is when creating a VM, in a profile, or later in each VM's **Windows** card: *Privacidad* (diagnostic data at the minimum the edition allows, no advertising ID, activity history, suggestions, Spotlight, Bing in Start, Copilot or Recall), *Sin apps de más* (also removes preinstalled apps such as News, Weather, Solitaire, Clipchamp, personal Teams and the new Outlook, plus OneDrive and widgets) or *Mínimo* (also turns off the telemetry, error reporting and unneeded services). Each level includes the previous ones, and a lower level undoes the settings of the higher ones; removed apps come back from Microsoft Store. Microsoft Defender, Windows Update, SmartScreen, UAC, the firewall, the Store and Xbox are never touched (a test enforces it). On Pro, Windows doesn't allow diagnostic data below "Required".
- Nine more apps in the catalog: Battle.net, EA app, GOG Galaxy, Ubisoft Connect, VLC, OBS Studio, Spotify, 7-Zip and WinRAR, each checked against its publisher's signature and, for pinned versions, its hash. 7-Zip isn't signed by its author, so it is pinned by hash only; Spotify refuses to install as administrator, so it installs as the VM's user.
- The app picker has a search box and category tabs, keeps to four rows and shows each app's own icon in color.

### Security
- Shared-disk imports only copy from this PC to the disk and fail closed: a link anywhere under the target, or a folder that can't be checked, stops the copy, and GpuVM's folders, Windows and folders containing them can't be imported. Steam is never pointed at a `SteamLibrary` that is a link.
- Templates and shared disks are readable only by Administrators and SYSTEM (Hyper-V grants each VM its own disks), not by every VM's worker process.
- App installers stay open, read-only for others, from their signature and hash checks until they have run, so nothing inside the VM can swap them in between.

### Changed
- Machine icons show an animal or an object (a fox, an owl, a planet, a rocket...) inside the square of the machine's color, instead of an abstract pattern; **Otro patrón** moves to the next one. The sidebar logo is the app's own icon.
- Moonlight's resolution, FPS and window mode sit side by side in one row in **Options**.
- Dialogs keep their header and buttons in place and scroll only their content, once (the app list no longer scrolls inside them). **Crear máquina** uses two columns, and its button, like **Guardar perfil**, stays disabled until the form is complete, with errors shown next to each field as you type.
- Buttons, checkboxes, sliders and focus use one fixed blue accent instead of each machine's color, so an action never looks red like a warning; red is kept for deleting and errors. The machine's color stays in its pattern.

## [0.3.0] - 2026-10-28

### Changed
- **Real audio without Steam.** VB-CABLE's output reached Sunshine as silence inside the VM; the sound that seemed to work came from Steam Streaming Speakers (lab 011). The VM now has GpuVM's own USB speaker, **Speakers (GpuVM Audio)**: a server inside the VM presents a USB audio device, usbip-win2 (Microsoft-signed drivers) plugs it in and Windows drives it with its built-in driver. It reaches Moonlight louder than Steam's speakers, needs no restart, comes back on its own after every restart and never leaves the VM (`127.0.0.1`, `LOCAL SERVICE`). Existing VMs move to it the next time they are opened (lab 012).
- The first boot no longer restarts the VM for audio.
- `components-update` skips components on hold; usbip-win2 stays on 0.9.8.0 until a lab proves a newer one.

### Security
- **The VM is isolated from your network by default.** It keeps internet, but reaches neither this PC nor your local network, except for the Default Switch's DHCP and DNS and the replies to the connections Moonlight opens. The rules live on the VM's virtual switch port, enforced by the host, so a damaged or infected VM can't remove them; they are refreshed before every start because the Default Switch changes the host's address. Turn it off per VM in **Options → Red** (for example, to reach a NAS). Not applied on an external switch, with a warning (lab 010).

## [0.2.0] - 2026-10-27

### Added
- **Library** (layers icon in the title bar) with three tabs:
  - **Profiles**: create, edit, duplicate and delete your own profiles on top of the built-in ones. Each keeps processors, memory, GPU share, disk size and type, Windows ISO, apps to install and how Moonlight opens (resolution, FPS, fullscreen or window). "Create machine" fills everything in from the chosen profile.
  - **Disks**: see which VM uses each disk, recreate a VM from a disk that was kept when its VM was removed, or delete free disks.
  - **ISOs**: the ISOs you used are remembered (with the machines that used them) and offered first; add or remove them from the list.
- **Apps to install in the VM**: Steam, Epic Games, Discord, Chrome, Proton VPN and Firefox. Chosen when creating a machine (installed the first time it opens) or later from the VM's Apps card. Each installer is downloaded inside the VM and only runs if Windows confirms it is signed by its publisher; pinned versions are also checked by SHA-256.
- **Paste into the VM**: a button copies the text on this PC to the VM's clipboard, ready for Ctrl+V. It only goes from the PC to the VM; the VM never reads this PC's clipboard.
- **Capture option** per VM (Options → Capture): "Standard" (default) or "Exclusive fullscreen", which also shows programs in exclusive fullscreen at any resolution. In that mode Windows' administrator prompts are not shown in the stream.
- **Grow the disk** from Options; the VM's C: drive grows on its own the next time it opens.
- **Open in a window**: Moonlight can open the VM fullscreen or in a window the size of the chosen resolution.
- **Preference "When quitting GpuVM"**: keep the machines running or shut them down cleanly.
- Click a machine's or profile's pattern to change it; the new one shows everywhere at once.
- Labs 008 (stream start time) and 009 (capture of exclusive fullscreen programs), and an end-to-end latency meter in `tools/latency`.

### Changed
- **Opening a VM is much faster**: when GpuVM has already turned the Hyper-V display off, Sunshine no longer reconfigures the display on every session, which made it re-test all its encoders. The first frame now arrives in about 2 s instead of 22–27 s (lab 008).
- The virtual display is kept as the only and primary display of the VM, so new windows always open where the stream shows them; nothing is changed when it's already set.
- In fullscreen, Alt+F4, Alt+Tab and the Windows key go to the VM instead of closing or leaving Moonlight (Ctrl+Alt+Shift+Q quits the stream).
- Windows Update no longer installs GPU drivers in the VM (they would replace the one copied from the host).
- The VM's CPU no longer hides features such as AVX2 (migration compatibility off).
- Labs 006 and 007 were rewritten: the host uses Hyper-V's root scheduler, where CPU reserve and weight have no effect, and the NVENC candidate equalled Sunshine's defaults.
- Waiting messages say what is happening (a Sunshine restart is no longer reported as a first boot).

### Fixed
- Applying Options failed on every VM with a virtual TPM (Hyper-V refuses to change the Secure Boot template once the TPM is initialized).
- Windows and programs could open on a hidden 1024×768 output of the shared GPU instead of the streamed display.
- Loading placeholders that were almost invisible or stacked without spacing; dialogs overflowing in narrow windows; misaligned app icons.

### Security
- Moonlight runs without administrator rights, so a compromised VM talking to it cannot reach an elevated process on the host.
- The VM's address is only trusted if it is inside the host's Hyper-V network, and the Sunshine API does not follow redirects.
- When the host must open a VM disk (driver update), it is mounted without a drive letter and links planted inside it are refused, so a VM cannot redirect writes to host files.
- `C:\GpuVM` and `%ProgramData%\GpuVM` are checked and restricted to Administrators and SYSTEM every time (VM processes get read-only access); the elevated process ignores modules and settings from the user's environment, and the release build has no development fallbacks.
- VMs cannot pose as a DHCP server or router on the network (DHCP and router guards on).

## [0.1.1] - 2026-10-27

### Fixed
- **Audio on Windows in other languages.** The VM never set up Sunshine's audio when Windows wasn't in English, because the cable's output has a translated name ("Altavoces (VB-Audio Virtual Cable)" in Spanish). It is now found by device type, so streams have sound on Windows in any language.
- **"Start and open" repairs the audio** of VMs created before this fix: when the VM's Windows password is saved, it makes Sunshine capture the cable's output if it isn't already.
- Sunshine only restarts when its settings actually change.

### Added
- MIT license.

## [0.1.0] - 2026-10-27

First version.

### Added
- **Desktop app** (Tauri 2 + React): every Hyper-V VM in one list, "Start and open" in one click, live CPU, memory and GPU stats, options (processors, memory, GPU share, Moonlight resolution and FPS), a create wizard and power actions. Light and dark themes with a custom title bar and window border that follow the theme.
- **Preferences**: theme (system, light or dark, also switchable from the title bar) and what closing the window does (quit completely or stay in the system tray). Opening GpuVM again shows the running window.
- **Windows VMs with the host GPU** through Hyper-V GPU partitioning (GPU-P): the Windows image is applied straight to a VHDX, the host driver is copied into the guest, and setup is unattended (local account, autologon, no OOBE).
- **Streaming**: Sunshine inside the VM captures a virtual display drawn by the GPU and encodes with NVENC; Moonlight on the host opens it. Pairing is automatic (the PIN is handed to Sunshine through its API).
- **Silent audio** with VB-CABLE (WHQL-signed), credited to VB-Audio as its license requires.
- **Self-repair on "Start and open"**: syncs the GPU driver when the host driver changed, waits for Windows and Sunshine, returns the Windows session to the GPU display, picks the virtual display in Sunshine and sets its resolution to match Moonlight.
- **Profiles** in JSON with inheritance (`balanced`, `max-performance`) and per-VM overrides.
- **Labs** to measure each improvement (baseline vs candidate) before adopting it, with seven labs opened.
- **CLI** `gpuvm.ps1` and PowerShell module `GpuVM` with the same features.
- NSIS installer (per machine, Program Files) with the module, profiles and guest scripts bundled.

### Security
- The elevated app only runs scripts from Program Files, and PowerShell 7 only from Program Files (MSI or Microsoft Store package folder).
- Changing data (labs, downloads) lives in `%ProgramData%\GpuVM`, restricted to administrators.
- Third-party installers are pinned by SHA-256 and verified again right before copying them into the VM.
- Streaming and guest credentials are encrypted with DPAPI.

[1.7.1]: https://github.com/alenj0x1/gpuvm/compare/v1.7.0...v1.7.1
[1.7.0]: https://github.com/alenj0x1/gpuvm/compare/v1.6.2...v1.7.0
[1.6.2]: https://github.com/alenj0x1/gpuvm/compare/v1.6.1...v1.6.2
[1.6.1]: https://github.com/alenj0x1/gpuvm/compare/v1.6.0...v1.6.1
[1.6.0]: https://github.com/alenj0x1/gpuvm/compare/v1.5.1...v1.6.0
[1.5.1]: https://github.com/alenj0x1/gpuvm/compare/v1.5.0...v1.5.1
[1.5.0]: https://github.com/alenj0x1/gpuvm/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/alenj0x1/gpuvm/compare/v1.3.1...v1.4.0
[1.3.1]: https://github.com/alenj0x1/gpuvm/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/alenj0x1/gpuvm/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/alenj0x1/gpuvm/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/alenj0x1/gpuvm/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/alenj0x1/gpuvm/compare/v0.9.0...v1.0.0
[0.9.0]: https://github.com/alenj0x1/gpuvm/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/alenj0x1/gpuvm/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/alenj0x1/gpuvm/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/alenj0x1/gpuvm/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/alenj0x1/gpuvm/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/alenj0x1/gpuvm/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/alenj0x1/gpuvm/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/alenj0x1/gpuvm/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/alenj0x1/gpuvm/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/alenj0x1/gpuvm/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/alenj0x1/gpuvm/tree/v0.1.0
