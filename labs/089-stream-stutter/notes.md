# Lab 089: slowdowns, black wedges, colour and the game-mouse shortcut on a person's machine

The person's report (2026-12-01), machine `my-machine` (Windows 10, RTX 4060 partition, 1920x1080 at 180 Hz,
H.264 35 Mb/s, one monitor as the main one): after a while the picture slows down, black wedges cover half the screen
for a moment (diagonal), the colours differ from the PC's, and Ctrl+Alt+Shift+C no longer frees the pointer.

## 1. Slowdowns and wedges: the PC's GPU lowers its clocks

| what | where | result |
| --- | --- | --- |
| viewer log | `Moonlight-*.log` stats | frames arriving slow from the machine (95-160 fps), host latency up to 58 ms; in one session 708 decode-queue overflows |
| helper log | `wgc-helper\*.log` (15 s lines) | capture 63-107 fps in the bad stretches, each unfinished frame ~15.5 ms, plain copies ~10 ms |
| `watch.ps1` | PC's GPU every 3 s + helper lines | **every** bad stretch matches the PC's GPU in P3/P5 at 210-390 MHz (otherwise P0 ~1500 MHz) |
| `tears.ps1`-style count (`tears.py`, screen at 60 fps) | no boost, 150 s | 136 one-frame tears, all after the GPU dropped to P3 (22:45:04) |
| `boost.py` (NvAPI_D3D_SetSleepMode, low-latency boost) | 4 min | 25/25 samples P0 at 2490 MHz, capture 180 fps, 0 tears in 90 s |

NVIDIA's driver picks its clocks from the PC's own programs; the work of a machine in a GPU partition doesn't count,
so with only the viewer's light load it drops to P5 after a while, and the machine's drawing, capture and encoding
slow down (Windows hands over half-drawn frames more often and they take ~15 ms to finish).

**Fix 1 (viewer, `app/gpuvm/gpuclock.*`)**: the viewer requests the boost on a small D3D11 device on the NVIDIA GPU
while it streams. Works inside the viewer's AppContainer ("GPU clocks kept up while streaming: yes"); nothing is
saved in the driver's settings. NVIDIA only.

**Fix 2 (Sunshine helper, `copy_complete_frame`)**: with the boost, ~4 tears a minute were left. They are opaque:
a whole-desktop redraw cleared to black or to a window's grey background with the video drawn as one triangle
(`w5808.png`, `w2-2094.png`), which the transparency check let through. Blocks at least 40 levels darker than in the
last frame (8 or more) are now suspect; a suspect frame is copied again until nothing is transparent and two copies
in a row are the same. The helper log shows them caught ("0 blocks transparent, 228 gone dark; finished after
1629 us, 3 copies").

| run (Big Buck Bunny 60 fps in Edge, 3 min each) | counted | real tears |
| --- | --- | --- |
| no fix (person's own video, P3) | 54/min | yes |
| boost only (`fix1.mp4`) | 3.7/min | yes (e.g. frame 5808) |
| boost + check, "nearly black" only (`fix2.mp4`) | 2.0/min | yes (grey ones) |
| boost + check, "40 levels darker" (`fix3.mp4`) | 2.0/min | **none**: all 6 are the video's own fast motion |

Capture with the video: 169-180 fps; unfinished frames finished in ~1.6 ms, none taken as they were.

## 2. Colour: 4:2:0

`color.ps1` draws known patches in the machine and reads them on the PC's screen: big patches arrive exact (±1 of
255), so the stream's colour range and matrix are right. Fine detail doesn't: 1-px stripes come out with a mean error
of 70/255 (pure red as 135,47,71), the 4:2:0 chroma of H.264. The person chose 4:4:4 always (HEVC; the PC's GPU
decodes HEVC 4:4:4), with recordings converted to H.264 when saved: a phase of its own.

### Full colour, built and measured

| check | result |
| --- | --- |
| viewer log | `Video stream is 1920x1080x180 (format 0x400)` (HEVC Rext 8-bit 4:4:4), bitrate 69 Mb/s once `--yuv444` is read before the default bitrate (Moonlight read it after) |
| `color.ps1`, 4:4:4 | big patches ±1; **1-px stripes 0.2/255** (was 70), red 254,0,0 |
| screenshot (`rec.ps1 -Key P`) of the stripes | 0.18/255: the AYUV picture read in full colour |
| recording at 60 fps (`rec.ps1 -Key R`), video playing | H.264 High 4:2:0, 59.9 fps, saved 0.5 s after stopping; viewer 1.2-1.4 cores while recording (0.18 idle) |
| recording at the picture's rate | Windows' encoder refuses 180 fps ("encoder-output"): saved at 120. First 93 fps (stream jitter dropped one frame in two), with a quarter-interval tolerance **119.9 fps**; saved ~27 s after a 21 s recording |

## 3. Ctrl+Alt+Shift+C

The person uses the mouse **For games** (relative). Ctrl+Alt+Shift+C is Moonlight's "show cursor", a no-op there.
Before 1.4.0 the sandboxed viewer couldn't clip the pointer, so it escaped anyway; since 1.4.0 the app clips it.
It now frees the mouse like Ctrl+Alt+Shift+Z: `cursor.ps1` saw the clip go from the main screen (0-1920) to the
whole desktop and the pointer reach the other monitor.

## 4. What the e2e run found

- **Copies of a template refused at open** ("showed another certificate"): the template kept the Sunshine certificate
  pinned for the machine it was made from (`certSha256`), while each copy's Sunshine makes a new one. Fixed: the
  template doesn't keep it and copies of older templates drop it. It also made the template's update fail.
- **A machine without a GPU streams 4:2:0**: its CPU encoder (libx264) offers H.264 only, whose 4:4:4 this RTX 4060
  can't decode, so the viewer takes 4:2:0 (never CPU decoding). Sunshine streams ~27 Mb/s, as before: Moonlight's own
  check halves the 4:4:4 default bitrate when no 4:4:4 format is left (the 69 Mb/s viewer log line comes earlier).
- **Deny on the administrator card, sometimes late** (`prompt-deny.ps1` opens a prompt and answers No through the
  secure desktop, GpuVM's fallback; the console can't answer, only the app): on the 4-core machine without a GPU, answering through the secure
  desktop takes ~8 s at rest, and over 15 s with the CPU stream running, so the first try can time out and the
  retry passes. Not from this work.

## Pitfalls met here

- A full-speed build (`ninja -j12`) with an 11-core, 11 GB machine on a 12-thread, 16 GB PC froze the PC (the viewer
  and the app hung, the PC had to restart). Build with `build-helper.ps1` (2 jobs, idle priority). The machine now
  has 8 cores and 9 GB, with the person's OK.
- A frame finder that kept every 1080p frame in memory (36 GB) starved the PC and the stream (16 % frames lost,
  "slow connection"). `tears.py` and `where.py` read one frame at a time.

## Tools

`diag.ps1` (helper and Sunshine logs), `stats.ps1` (helper 15 s lines), `watch.ps1` (GPU clocks + helper),
`load.ps1` (a YouTube video in Edge with its own profile), `tears.py` / `where.py` (count and show tears),
`color.ps1`, `cursor.ps1`, `rec.ps1` (a screenshot or recording through the viewer's shortcut, checked with ffprobe),
`recfps.ps1` (Settings > Captures > Recordings through the app's page), `prompt-deny.ps1`, `boost.py`, `helper-swap.ps1` (a helper build into a running machine through the
agent channel, `-Restore`), `build-helper.ps1`, `open.ps1`, `shot.ps1`, `timer.ps1`. All need an elevated shell.
