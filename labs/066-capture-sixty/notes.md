# Lab 066: is the capture why 60 FPS is less smooth than in lab 021?

**Question:** lab 021 (Nov 8) measured 60 FPS + V-Sync + frame pacing at ~59 updates/s and ~1 % stutter (DDX capture,
VM display at 60 Hz). Lab 065 (Nov 23-24) measured the same setting at ~43-48 updates/s and 1-24 % stutter on Hyper-V
and HCS copies of `normal-tpl`, which capture with WGC (GpuVM's Sunshine fork and its helper). Is the capture the cause?

## Procedure

`run.ps1` (elevated, takes `C:\GpuVM\.lab-lock`, leaves nothing behind): a local reference (the bar on the host),
then one GpuVM disposable copy of `normal-tpl` (4 vCPU, 4 GB, Hyper-V GPU-P), `tools/latency/motion-target.ps1` in it,
Moonlight paired with it, its display set to 1920x1080 @ 60 Hz with `Set-GuestDisplayResolution`. Every sample:
Moonlight at 60 FPS + V-Sync + frame pacing, borderless, `tools/latency/motion-meter.ps1` for 20 s on the host screen
(1920x1080 @ 179 Hz). Arms, changed only in the copy:

| Arm | What changes |
| --- | --- |
| `wgc` | the product as it is: `capture = wgc`, the helper's unfinished-frame check on (lab 063) |
| `wgc-nocheck` | same, with `tools\gpuvm-frame-check-off.txt` (the check's off switch) |
| `ddx` | `capture = ddx` in `sunshine.conf`, Sunshine service restarted (what lab 021 used) |

Each sample proves its arm from the guest: helper logs created during it, the check's `on`/`off` line, Sunshine's
capture lines, and the helper's unfinished-frame counters summed over the sample. Round 0 is one `wgc` sample with
Windows' network panel still open (see below); then the panel is closed and the arms are interleaved in rotating order.

## Results (2026-11-24, host GPU 1-9 % before each run, 179.8-180.1 reads/s in every stream sample)

**DDX gives no moving picture today.** First run (`out/20261124-001845.json`): `wgc` had a picture in 9 s; `ddx` showed a
frozen frame (the screenshot has the bar, but it never moved in 60 + 20 s) although Sunshine logged a 59.9993 fps
capture. Same as lab 055: on GpuVM's virtual display over GPU-P, Desktop Duplication loses access after every frame.
Lab 021's DDX setup can't be reproduced on today's machines, so the WGC vs DDX A/B can't be run (the product dropped
DDX on Nov 21 for this reason).

**A new copy shows Windows' "Redes" panel over the right 18 % of the screen** (network discovery, hosted by Explorer,
`out/20261124-001845-wgc-r1.png`). The bar is hidden behind it for 18 % of each sweep, so fewer updates are counted.
The run closes it (Esc + a click on the target inside the VM, `NewNetworkWindowOff` set) and checks the picture's
right edge for its blue before every sample.

Valid runs: `out/20261124-003508.json` (4 rounds) and `out/20261124-004746.json` (6 rounds). Panel closed:

| Arm | Updates/s (each sample) | Stutter % (each sample) | Mean upd/s | Stutter mean / median |
| --- | --- | --- | --- | --- |
| `wgc` (product) | 55.4 47.6 45.2 54.8 / 54.0 53.2 52.2 55.8 47.2 54.5 | 3.2 21.4 23.1 5.7 / 5.1 9.3 8.3 4.2 17.6 7.4 | 52.0 | 10.5 / 7.9 |
| `wgc-nocheck` | 56.0 54.3 54.9 53.5 / 52.8 49.7 57.5 54.6 49.6 50.8 | 5.4 5.2 6.3 5.9 / 10.1 13.9 2.9 3.8 16.0 11.8 | 53.4 | 8.5 / 6.1 |

With the panel open (round 0 of five runs): 48.6, 49.9, 36.7, 48.4, 47.1 updates/s; stutter 2-32 %.

Unfinished-frame check counters (run 2): it waited on 0-7 frames in most `wgc` samples, and on 33 frames (510 ms in
total) in the worst one (17.6 % stutter). Every wait lasts ~15.5 ms, a whole 60 Hz frame: Windows finishes the frame
only by the next composition. `wgc-nocheck` samples had 0 waits and still reached 10-16 % stutter.

## Reading

- **The capture mode can't explain the gap, and can't be A/B'd**: DDX doesn't move on today's virtual display.
- **The helper's unfinished-frame check is not the cause.** Run 1 looked like it (check off steady at 5-6 %, on at
  3-23 %), run 2 reversed it (off 3-16 %). The two arms overlap; the means differ by 1.4 updates/s and 2 points of
  stutter, inside the swing of each arm. It costs one whole frame per caught frame at 60 Hz, which adds a little in
  the samples where it fires a lot (33 waits), but most bad samples had few or none.
- **Part of lab 065's lower updates/s is probably the network panel**: its copies were new `normal-tpl` copies like
  these, and with the panel open this lab read 37-50 updates/s against 45-58 closed. Not proven for lab 065 (it kept no
  screenshots of good samples). Its stutter swings are not explained by the panel: they happen here with it closed.
- **Still open: stutter swings 3-23 % between identical 20 s samples, with the panel closed, on either WGC arm.** With
  the panel closed the best samples (54-58 updates/s, 3-4 %) come close to lab 021; the average doesn't.

## Next suspect

Where the frames are lost: the stream side (capture/encode delivers fewer than 60 frames, or uneven) or the client
side (Moonlight's frame pacing on a 179 Hz host). Next probe: the same samples opened with GpuVM's viewer, which
reports received vs rendered FPS and network drops every second (`Get-LatencyViewerStats`), plus the helper's own
frame intervals, so a bad sample says whether the frames never arrived or arrived and were not shown. Lab 021 also ran
upstream Sunshine on another VM (`win10`); the fork and the virtual display driver changed since.

## Notes

- `Win32_VideoController.CurrentRefreshRate` in the guest still says 179 Hz after the display is set to 60 Hz; Sunshine's
  log ("Adjusted capture rate to 59.9993fps") and `Set-GuestDisplayResolution`'s answer are the proof.
- A scheduled task running as the guest's user can't write to `C:\GpuVM` (admin only): user-side probes use
  `C:\Users\Public`.
- The local reference read 90 reads/s in 3 of 6 runs (instead of 179): something on the host halved the meter then.
  The stream samples all read at 180/s, so they are unaffected.
- One run failed at pairing ("Sunshine did not record the pairing"); the next one paired normally.
