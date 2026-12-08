# Lab 095: display driver resets (TDR) around the machine's administrator prompt

## Question

During the real layer a display driver timeout (TDR, System 4101 + nvlddmkm 153) happened right after R60: an
administrator prompt in the machine (its secure desktop) answered by Escape with the viewer in front, while the
agent's light recording ran. Does that cycle make the driver time out, and which part of the viewer's work matters:
decoding on the GPU, or encoding (the last 30 s and the agent's recording)?

## Method

`run.ps1 -Real <tests/real>`: one disposable machine with the GPU (agent-tpl, 4 GB), its viewer in front, and the
real layer's R60 path repeated: the agent starts `cmd` elevated, the prompt is listed, a click on the picture takes
control, Escape answers No, the machine goes back to the agent.

Four arms, each in a viewer session of its own (the viewer restarted between arms through the panel's Disconnect):

| Arm | Decoding | Last 30 s + agent's recording |
| --- | --- | --- |
| gpu-dec+enc | GPU (default) | on |
| gpu-dec | GPU | off |
| sw-dec+enc | software (`videodec=2` in the machine's viewer sandbox ini) | on |
| sw-dec | software | off |

Each arm proves its switch before it measures: a new viewer pid, the viewer's VideoDecode engine use (on or ~0), the
Stop that saved the agent's recording when encoding is off. Arms run in rounds; the second round runs them in reverse.
A copier keeps any LiveKernelReports dump; the run stops at 2 resets or when DWM isn't running after one.

## Results (2026-12-08, driver 621.47, out/full1)

- 96 cycles (24 per arm), every one complete: prompt listed, answered by Escape, machine handed back; 7 s median,
  9 s at most.
- **0 display driver resets** and no 4101 / nvlddmkm event in the 25 minutes. With 0 of 24 per arm, the rate of a
  reset per cycle is under ~12 % per arm and ~3 % overall (95 %, rule of three): the cycle alone doesn't bring the
  timeout on.
- The viewer's own load per arm (5 s each, from the GPU engine counters and its CPU time):

| Arm | VideoDecode | 3D | CPU (one core = 100 %) |
| --- | --- | --- | --- |
| gpu-dec+enc | 31-32 % | 16 % | 88-92 % |
| gpu-dec | 16 % | 7-9 % | 17-24 % |
| sw-dec+enc | 0 | 0 | 265-275 % |
| sw-dec | 0 | 0 | 75-83 % |

  The recording is encoded on the CPU (Windows' encoder), but it doubles the viewer's use of the GPU's decoder and 3D
  engine (the frames it copies out).

## Instrument notes

- The viewer's command line holds the machine's address, not its name: a selector by name never found it, and the
  first passes compared arms on one viewer that never restarted. The real layer's R27 used the same selector and
  could not see a viewer left behind (fixed there).
- Opening the side panel takes control: the agent's next command was refused until the machine was handed back.
- `Get-Counter -Continuous` with a wildcard keeps the instances that existed at its start: the 1 s engine log never
  saw the viewers. The sampler now reads once per call.
