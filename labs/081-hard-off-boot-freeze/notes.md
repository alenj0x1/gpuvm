# Lab 081: one start in three froze after a power-off

Question: a machine with a shared disk attached sometimes started without its agent ever answering (90 s and on).
Why, and can GpuVM get it running?

`run.py <machine> <boots> hard|clean` turns the machine off (`gpuvm-host hcs off`), starts it (`hcs start`) and waits
up to 90 s for its agent to answer `sys.info` through the service's agent pipe, `<boots>` times. With `clean` it asks
Windows to shut down (`sys.power`) between starts instead. Run as administrator with the GpuVM service running; the
machine needs GpuVM's agent.

## Findings (2026-11-28, Windows 10 Pro 19045, RTX 4060, a copy of `agent-tpl`)

- **The shared disk had nothing to do with it.** With the disk, without it, without the GPU, without network
  isolation, with the app closed and no disk queries, waiting 3 or 20 s between power-off and start, or keeping each
  good start on 45 s before the power-off: every run froze one start in three (2 of 6, 2 of 6, 2 of 8, 3 of 9...),
  always the third, and the count went on from one run to the next.
- **A power-off that pulls the plug is what does it.** Shutting Windows down between starts: 0 of 7.
- **What a frozen start looks like:** Windows boots, GpuVM's agent connects about 2.7 s after boot (its log says so),
  the service accepts it and even answers a `sys.info`, then the connection drops two seconds later (10053) and the
  agent never dials again. The machine's processors run ~5.7 s and then stop: 0.01 s in 10 s, while HCS says
  `Running`. Windows writes no event from that start; the next start logs 6008 (unexpected shutdown).
- **Not it:** `bootstatuspolicy IgnoreAllFailures` and `recoveryenabled No` on the guest's boot entry changed nothing.
- Root cause inside Windows not found (it would take a kernel debugger).

Product: `machine::start` watches a start of a machine with GpuVM's agent for up to 40 s. When its agent doesn't stay
connected for 5 s and its processors gain under 0.1 s in 6 s (after the first 12 s), the start froze: it is turned
off and started again, up to 2 times, each with 2 more tries for the GPU held that the power-off often leaves. With
it, `hard` runs gave 0 hung of 9 (no GPU) and 0 of 12 (GPU); a frozen start then took 23-45 s instead of never. A good
start now returns once the agent has stayed connected 5 s (about 10 s instead of 1-2 s).
