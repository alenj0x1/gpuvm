# Lab 079: the two-minute wait of a GPU machine's start

Question (from lab 076): while one GPU machine runs, a second one sometimes boots only ~120 s after its start. Does
the way the GPU is asked for change it, and can GpuVM avoid the wait?

`run.ps1` makes machines A and B from `agent-tpl` (2 GB, 2 CPUs, NVIDIA GPU), starts A, then starts and shuts down B
`-Trials` times for each way of asking for the GPU (`list:<amount>` per GPU in List mode, read from
`GPUVM_LAB_GPU_AMOUNT` by debug builds, or Windows' `default` mode). Each trial records how long the `start` call
took, when B's agent answered, and B's processor time (`hcs props`, `Statistics.Processor.TotalRuntime100ns`) every
0.75 s for its first 6 s. `-NoUnstick` turns off the service's restart of a stuck start (debug builds).

## Findings (2026-11-27, Windows 10 Pro 19045, RTX 4060)

- **The way of asking doesn't matter.** Slow starts (agent after ~115-128 s): List 65535 1 of 5, List 1 5 of 8,
  Default 1 of 2. Machine A, alone with no other GPU machine running, waited 128 s once too.
- **A stuck start is visible at once:** its processors stay at 0.01-0.02 s of run time while it waits; a start that
  boots passes 0.1 s within a second and ~1 s by the second second.
- **Asking for the GPU again doesn't help:** removing the GPU and asking for it again on a stuck start still booted
  only at ~115 s (2 of 4 trials stuck, both waited the full time).
- **Ending the stuck start and starting again does:** with the service ending a start whose processors haven't run
  after 5 s and starting it again with a new network port (the old one stays attached a moment, error 0x803B0014),
  0 of 10 starts were slow. Three needed a restart (start call 7.5-12.2 s instead of ~1.8 s; one restarted twice);
  the agent then answered within 2 s every time. The stuck start hadn't run any guest code, so nothing is lost.

Product: `machine::start` restarts a start stuck waiting for its GPU (up to 3 attempts, its guest and runtime state files made again before each one) and logs it in the service's
log. Known: a start can take 5-12 s more while Windows holds the GPU, instead of two minutes.
