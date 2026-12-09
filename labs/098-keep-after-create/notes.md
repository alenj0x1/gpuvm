# Lab 098: a disposable machine kept right after it was created counts as disposable again

## Question

In the real layer, R24 failed once in about 40 runs. The machine was kept through the console right after
`create_disposable` answered. Forty seconds later `restore_point_create` answered "A disposable machine can't keep
restore points". Was the Keep lost, and by whom?

## Method

`run.ps1 -Real <tests/real>` follows R24's path, attempt after attempt:
1. `create_disposable` through MCP;
2. `Set-GpuVMDisposable -Keep` through the console, at once;
3. `write_file`;
4. a 45 s watch.

A thread reads `<root>\<name>\gpuvm.json` every 20 ms from before the creation and records each change: its time,
whether `disposable` and `keptAt` are there, and the top-level keys added or removed.

## Results (2026-12-09, out/run1, installed build 1d279d46)

Three attempts ran before the lab was stopped to ship the fix. None lost the Keep. All three show the gap that loses it.

**Attempt 1:**

| Time | Change |
|---|---|
| 00:26:23.428 | `create_disposable` answers |
| 00:26:23.470 | Keep answers |
| 00:26:23.479 | `disposable` removed, `keptAt` added |
| 00:26:39.750 | `guestRootLocked` added, a save by the opening's pending work |
| 00:26:45.387 | `diskExpandedBytes` added, after a 5.6 s guest command |
| 00:26:46.578, 00:26:46.800 | two more saves (the new computer name, then the shared disks and apps) |

`guestops::pending_work` reads the state, runs a guest command and saves the copy it read. When Keep lands between
that read and that save, the old copy is written back with `disposable` in it. The machine then counts as disposable
again: restore points are refused, and it can be deleted when turned off.

The watcher also hit "the file is being used by another process" twice, while `ReplaceFileW` swapped the file in.

## Fix (#46)

- `state::save` takes `gpuvm.json.lock`, one saver at a time across processes. Under that lock it never brings
  `disposable` back over a state that has `keptAt`.
- `state::update` reads, changes and saves under the lock. Keep uses it.
- Unit tests:
  - a stale copy saved after Keep stays kept;
  - 4 threads × 25 updates lose none.

## The cause removed (#47)

The opening's pending work now sets each of its keys with `state::update`, on the state as it is at that moment. It
no longer saves the copy it read before its guest commands, so a setting changed while a machine opens is kept too.
Connect's `save_with` uses the lock as well. The other savers read the state right before they save it, so their
gap is milliseconds; under the lock, Keep can't land inside it.
