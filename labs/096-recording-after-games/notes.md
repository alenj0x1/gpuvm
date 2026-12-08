# Lab 096: the agent's recording can't open its viewer right after games mode restarts the machine

## Question

In the real layer R29 failed now and then with "agent recording …: couldn't open the viewer: Failed to connect to
172.29.0.2", and the next check, R14 (open_viewer), took about 2 minutes and two viewer starts instead of 40 s. Both
happened right after the games mode checks (R80-R85), which turn the machine off and on with "Shut down and apply".
Where does the opening go wrong?

## Method

- `run.ps1 -Real <tests/real>`: games mode on and off, cycle after cycle, on one disposable machine taken by an agent,
  with the machine's own view (clock, boot time, Sunshine's process, System events) read over hvsocket. It never
  reproduced: in this path the recording didn't open a viewer of its own at the moment of the restart.
- What reproduced it was the real layer itself, limited to the steps before the viewer
  (`tests/real/run.ps1 -Only 'GPU','mock drift','network','guest security','games mode','viewer'`), with `watch.ps1`
  running beside it. The watcher writes, with this PC's time, every new line of app.log and host.log, every viewer
  process that starts or ends (pair or stream, and to which address), and every change of the viewer's WFP permits to
  the machine's Sunshine port.

## Results (2026-12-08)

Before the fix, 4 partial runs: R29 failed once (run 3). The timeline of that run:

| Time | Event |
| --- | --- |
| 15:40:30.9 | the recording's Connect-GpuVM puts the viewer's permit to 172.29.0.2 in place |
| 15:40:36.5 | games mode turns the machine off: the stop takes the permit back |
| 15:41:45.4 | a stream viewer starts for 172.29.0.2 with no permit |
| 15:42:26.0 | app.log: "agent recording …: couldn't open the viewer: Failed to connect to 172.29.0.2" |
| 15:42:44.5 | the next opening puts a new permit in place; its viewer works (R14 in 121 s, 2 starts) |

The service logged nothing in between. Connect-GpuVM was still waiting for Sunshine when the machine went off. The
machine came back and Sunshine answered, so none of its calls failed, and it gave the launch it had prepared for the
start before: that start's permit was gone. The app's start-over didn't apply either. It reads which start a viewer
is for after Connect-GpuVM answers, so the failure looked like one on the same start.

## Fix and verification

Connect-GpuVM now compares, right before it gives the launch, the compute system's start time and Windows' boot time
with those it prepared for. If either changed, the opening fails with "The machine restarted while it opened." and
its existing start-over opens it again on the new start (a new permit, Sunshine and the display prepared again).

With the fix installed, 6 partial runs: 30/30 each, R14 and R29 6/6. In every run the watcher shows the same
pattern: a permit taken back by the restart, then a new permit and the viewer starting a few seconds after it. Before
the fix, that pattern ended in the failure above.

## Limits

- The app reads which start a viewer is for right after Connect-GpuVM answers. A restart in the few milliseconds
  between the two still counts as one on the same start.
- One partial run before the fix also failed R14 with the main window over the picture. The viewer had been marked as
  not visible, and the watcher wasn't keeping the app's `cover:` lines. It did not happen again in the 6 runs after.
