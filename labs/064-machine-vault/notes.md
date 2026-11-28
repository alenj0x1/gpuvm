# Lab 064: machine vault (BitLocker container per machine)

Question: can a GPU-P machine live inside a VHDX vault encrypted with BitLocker (password protector), be
unreachable while locked, and come back intact? What does it cost?

`run.ps1 -Phase Vault` (container only) and `-Phase Full` (copy of normal-tpl, 4 GB, RTX 4060 partition). Both leave
nothing behind (VM, folders, lock). Raw output in `out/` (git-ignored).

## Results (2026-11-23, one Full run + two Vault runs)

| Step | Time |
| --- | --- |
| Create 80 GB dynamic vault, format | 5.5 s |
| BitLocker XTS-AES-256, used space only | 1.5 s |
| Lock (BitLocker lock + dismount) | 0.3-0.6 s |
| Unlock (mount + unlock + folder path) | 0.5 s |
| Hyper-V sees the machine again after unlock | 30 s (VMMS rescan) |
| Move a fresh template copy into the vault (Move-VMStorage) | 17 s |
| Boot to PowerShell Direct, plain / from vault | 33.2 s / 34.1 s (restart 33.4 s) |

Locked: the VM shows `OffCritical`, "Cannot connect to virtual machine configuration storage"; `Start-VM` is refused;
the disk file does not exist. An admin mounting the container without the password gets `LockStatus Locked`,
file system `Unknown`, nothing readable. After unlock the GPU (RTX 4060) is `OK` in the guest.

Disk inside the guest (unbuffered, write-through; 1 GB sequential, 10 s random 4 KB; 2 interleaved rounds):

| Arm | Seq write MB/s | Seq read MB/s | 4K read IOPS (p50 / p99 ms) | 4K write IOPS (p50 / p99 ms) |
| --- | --- | --- | --- | --- |
| plain | 1340, 1482 | 1074, 1913 | 5697, 6911 (0.14 / 0.26-0.62) | 10869, 10445 (0.09-0.10 / 0.13-0.15) |
| vault | 1060, 1048 | 1609, 1828 | 5304, 6079 (0.15-0.16 / 0.30-0.80) | 8498, 9110 (0.11 / 0.14-0.22) |

Vault cost: sequential write about -25 %, random write about -15 %, random read about -10 %, +0.015 ms per 4 KB op.
Sequential read is noisy (warm-up), no clear cost. Boot time unchanged.

## Findings

- `Save-VM` is refused with GPU-P ("assigned one or more GPU partitions"), confirmed again.
- Hibernation inside the guest is impossible: "El firmware del sistema no permite la hibernación" (Hyper-V gen 2
  firmware has no S4; graphics also disables S1-S3). Locking a running machine = clean shut down.
- VMMS needs ~30 s to see the configuration again after unlock: the product must wait for "Operating normally"
  (or trigger a rescan) before starting.
- Only the machine's own disk moves into the vault; a template copy's parent (the template's read-only layers)
  stays outside. Templates hold no personal data, but a template made from a personal machine would.

Not yet measured: a full (non-template) machine moving in (size-bound, one time), a vault on a nearly full disk,
idle auto-lock behaviour, restore points inside the vault.
