# UI tests (layer 1)

The React UI, built for production, runs in headless Edge (the engine WebView2 is built on). Tauri's IPC is
replaced with a fake service, so every `invoke` and event the page uses is the real code path of the installed
app. Nothing is installed, no machine runs, and nothing touches the PC's windows, mouse or keyboard.

```
npm run test:ui                      # all of it, in parallel
npx playwright test power            # one file
npx playwright test --repeat-each 10 # confidence run: any failure is a real one
```

## Pieces

- `harness/index.html` and `boot.ts`: the page. They install `mockWindows(label)` and `mockIPC`, then load `src/main.tsx`.
- `fake/world.ts`: what the fake service knows (machines, profiles, disks…). Tests start from `defaultWorld()`.
- `fake/backend.ts`: answers every command. `ps:*` and `lock_ps:*` work like the service, and `job:*` runs a job.
  Jobs end at once (`jobs: "auto"`) or wait for the test (`jobs: "hold"`). A command it doesn't know fails the test.
- `support/gpuvm.ts`: the `app` fixture.

## The `app` fixture

| Call | What it does |
|---|---|
| `app.open({ label, world, jobs, answers, prefs })` | Opens a window: `main`, `status-notch`, `agent-dock`, `prompt`, `viewer-panel`, `agent-live`. |
| `app.sent(cmd, args)` | Waits until the page sent `cmd` with args that include `args`. On failure it lists the last commands. |
| `app.count(cmd)` | How many times `cmd` was sent so far. |
| `app.emit(event, payload)` | Sends a Tauri event once the page listens to it. |
| `app.fail(cmd, message)` / `app.answer(cmd, value)` / `app.hang(cmd)` | The next call to `cmd` fails, answers that, or never answers; with `once` false, every call. One-time ones answer first, in order; a later standing one replaces the one before. Set before `open`, they hold from the page's first read. |
| `app.change(w => …)` | Changes the fake world, e.g. a machine's state. The page sees it at its next read. |
| `app.tick(ms)` | Moves the page's clock ahead: polls and waits that fall due run at once. |
| `app.holdJobs()`, `app.finishJob(cmd, outcome)`, `app.jobProgress(cmd, text)` | Drive a job step by step. |
| `app.allowError(/…/)` | An error the test causes on purpose. Any other page error, `console.error` or `log_ui_error` fails the test. |

Command names: `ps:Get-GpuVMOverview`, `lock_ps:Unlock-GpuVM`, `job:Connect-GpuVM`, or the Tauri command itself (`viewer_reveal`).
What a window sends another with `emitTo` is recorded as `plugin:event|emit_to`.

## Rules

- Assert what the app does: the command and its arguments, and what the person sees. Never "nothing broke".
- No sleeps, retries, skips or `fixme`. `rules.spec.ts` fails if a spec has one.
- A failure is either an app bug or a test bug. A test bug is fixed in the test. An app bug is reported, and its
  test is marked `test.fail(true, "app bug: …")` until the app is fixed. That mark fails the run when the bug is gone.
- Every new test passes `--repeat-each 10` before it is merged.
