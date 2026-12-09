# Lab 097: a file dragged onto the picture that never gets the drop

## Question

In the real layer, R61 failed once in about 17 runs since the R60 fix: "Drop to send" showed over the picture, but
the drop area never took the drag and the file didn't arrive in the machine. Is the drop area unreliable, or did
something outside the app move the drag?

## Method

`run.ps1 -Real <tests/real>`: one disposable machine with the GPU and its viewer in front. Each attempt follows R61:

1. The person's click takes control, and the machine goes back to the agent, as after R60.
2. Explorer opens on a new file beside the picture.
3. The file is dragged onto the picture with the same moves R61 makes.

Every few moves of the drag record, with time:
- the foreground window;
- the window under the target point;
- the keys Windows holds down;
- whether the drop area shows and whether it took the drag.

An attempt fails when the file doesn't reach Desktop\Received within 30 s.

## Results (2026-12-08, out/run2)

- 30 attempts, 30 measured, **30 files arrived**.
- Nobody touched the mouse or the keyboard during the run.
- The real layer's failed R61 happened while the person moved the mouse during the run. The drag is driven with
  injected input, and a real move in the middle of it takes the pointer off the drop area. That is a test
  disturbance, not an app error.
- "Taken" (the `drop-veil over` class seen through UI Automation within 3 s) was false in every attempt, including
  the ones that worked. R61 doesn't require it, but the detail it prints ("taking the drag: False") is not evidence
  that the drop area refused the drag.

## Instrument notes

- The first run stopped at its first attempt: a sample stored in `$s` replaced the real layer's session `$S`, since
  PowerShell names ignore case.
