# Lab 088: deleting a machine's network drops the PC's Ethernet

Follows lab 087. Windows 10 19045, Intel I219-V (e1dexpress 12.19.1.37, 2021), Intel PROSet 26.2 with its
monitoring service, FortiClient's NDIS filter on the adapter. Shell elevated.

## Phase 1: what the logs say (read-only, while an e2e pass ran)

What GpuVM does: an isolated machine gets an HCN network `Type: Internal`, no flags, no policies, a static /24 and
no gateway (`net.rs::isolated_network_document`); its host adapter gets WFP filters at the ALE and forward layers
and has IPv6, SMB, LLTD and NetBIOS unbound. Every power-off (and every start, which first removes a leftover)
deletes the network: port, then `HcnDeleteNetwork`, then the filters. Nothing binds to the physical adapter: no
External switch, `vms_pp` is off on Ethernet. The shared "GpuVM" network is ICS (flags 11), deleted only by tests
and uninstall.

What a drop is: not a link flap. Every drop starts with Wcmsvc 1027 "NDIS adapter removal" for the Ethernet
interface ~30 ms before e1dexpress 27, then 1026 "arrival" ~0.7 s later and e1dexpress 32 ~3.5 s after that; the
adapter's `DEVPKEY_Device_LastArrivalDate` moves to that moment (20:14:56 for the 20:14:56 drop). So the Intel
adapter's device is stopped and started again (a PnP restart). Then ICS re-initialises the Default Switch and GpuVM
adapters, which follow their public adapter. The physical adapter's registry key isn't written (no advanced
property change), setupapi.dev.log shows only HNS deleting `ROOT\VMS_MP` and `ROOT\VMS_VSMP`, NetSetup hasn't logged
since boot (no binding change), and no log names who asked for the restart.

All of the System log (since 2026-11-04), each switch deletion against the first e1dexpress 27 within 25 s:

| Deleted switch | Deletions | Followed by a drop |
|---|---|---|
| isolated `GpuVM-*`/`GpuVM.*`, no switch made within 12 s | 248 | 242 |
| isolated, another switch made within 12 s (other name) | 88 | 33 |
| isolated, the same name made again within 12 s (a restart) | 231 | 71 |
| "GpuVM" (ICS, tests) | 14 | 13 |
| Default Switch / WSL (boot, made again at once) | 22 | 0 |

By the time to the next switch creation: none within 30 s -> 218/220 drop; within 1 s -> 13/81. Lag from the
deletion: 0.1 to 24.8 s, median 6.1 s, spread evenly over 0-18 s. Drops with no deletion in the 25 s before: 2 of
360 (11-18 and 11-27, before or between test days). Drops began on 11-24, the day isolated networks shipped (the
adapter hardening came on 11-29, so it isn't the cause).

Intel's monitoring service (`IProsetMonitor.exe`, pid 5192) watches Hyper-V through WMI
(`__InstanceOperationEvent WITHIN 10` on Msvm_ExternalEthernetPort, VLANEndpoint, SyntheticEthernetPort,
ComputerSystem, port VLAN settings); its subscription is cancelled (0x80041032) after every switch deletion and it
subscribes again every ~10 s; the Intel NCS2 WMI provider is often loaded a few seconds before a drop. Its binary has
a `HyperVMonitor` (team/VLAN updates written to ANS) and an `OSEventMonitor`. HCS machines don't appear in
Msvm_ComputerSystem; the switches do appear in Msvm_VirtualEthernetSwitch.

## Hypotheses

1. Intel PROSet (monitoring service / NCS2) reacts to a vSwitch and its host adapter going away and restarts the
   Intel adapter; a new switch soon after supersedes the pending reaction. Fits the 10 s polling, the lag spread
   and the "made again" suppression; doesn't explain why it happens with no team or VLAN.
2. The e1dexpress driver (or NDIS on its behalf) asks for its own restart when the host's switch topology changes.
3. Something in Windows' HNS/ICS path for Internal and ICS networks with a host adapter (Default Switch and WSL
   deletions never dropped, but they were always made again at once, so they don't tell).
4. GpuVM's own extras (WFP filters on the adapter, unbinding its services): to rule out with the `bare` variant.

## The lab (phase 2)

`run.ps1 -Variant <v> [-Rounds 5] [-Gap 45] [-WithoutProset]` starts `watch.ps1` in the background (every ~125 ms:
the Ethernet link, which interface holds the route to 1.1.1.1, whether the gateway answers a ping, and every 2 s the
adapter's last PnP arrival; ~8 samples/s, one line per change), then makes and deletes networks through
`cargo test --bin gpuvm-host lab_network_delete_link -- --ignored` (marks in unix ms), then `analyze.ps1` gives per
deletion: dropped, lag, outage, e1dexpress 27, adapter removal, new arrival; and drops outside the run.

Order, 45 s between deletions (longer than the longest lag), nothing else made in between:

| Run | Variant | Tells |
|---|---|---|
| A | `gpuvm` x5 | the baseline, exactly as GpuVM does it |
| B | `bare` x5 | without filters, hardening or port |
| C | `vmswitch` x5 | an Internal switch made and removed by Hyper-V, not HCN |
| D | `bare -WithoutProset` x5 | hypothesis 1 (the service is started again at the end) |
| E | `private` x5 | a switch with no host adapter |
| F | `keep` x10 | one network kept, only ports come and go: the reuse fix |

Then the candidate fix, by what the runs show: isolated networks become a pool of slots ("GpuVM.s<n>") that a
machine takes at start and gives back at power-off (port deleted, filters kept, the network left empty), so a
power-off, a restart and a disposable's destruction delete no switch; a slot is deleted only at uninstall or when
its adapter can't be trusted (lost address, filters that can't be checked). Measured with 10+ disposable
create/destroy cycles and 0 drops. If the cause is outside GpuVM (Intel's service), the fix is what
GpuVM can do (no deletion where one isn't needed) plus a plain explanation of the remaining case.

## Phase 2: the fix and what it measured

Runs A-E were skipped to save time (the Intel service was never touched), so the initiator of the adapter restart
stays unproven; the fix avoids deleting switches, which removes the trigger whatever it is.

The fix: isolated networks are slots ("GpuVM.slot<n>", id from n) taken at start and given back at power-off (only
the port goes), reset for each machine (address only on its adapter, no host route overlapping, filters put again,
neighbour cache emptied, viewer permits to its .2 revoked, the new port its only one, under the cross-process lock;
a port listing that can't be trusted hands out nothing). The service checks the slots at its start, on every address
or route change and every minute: free slots overlapping another host network go at once, more than 4 free ones go
once no isolated machine runs, ports a power-off couldn't delete are deleted again. Forwarded traffic into an
isolated adapter is blocked whatever interface it came from (Windows accepts the filters: `lab_interface_filters_are_accepted`).

| Run | What | Deletions/destroys | Drops |
|---|---|---|---|
| F `keep` x10 (dev binary) | port taken from the pool and given back, 30 s apart; take ~160 ms | 10 | 0 |
| Installed build, disposables from agent-tpl | create, then destroy, 30 s+ apart (one via `hcs off` + delete) | 10 | 0 |

No e1dexpress 27 after 21:49:58 (the last drop of the old build), the watcher saw the link, the route and the
gateway steady through both runs. Slot reuse: lab088-c2 got slot0 (172.29.1.2) after c1 left it, one port on it, the
host's neighbour entry for .2 was the new machine's MAC, 10 GpuVM filters on each isolated adapter, `hcs list` gave
`vEthernet (GpuVM.slot0)` as its host adapter. A template update that failed to start (0x800705AA, memory) took a
second slot for 10 s and gave it back; that slot stays free.

The worker's "couldn't create the isolated networks' lock": the service (SYSTEM) made the mutex with its default
DACL, which gives administrators only read and execute, and the worker asked for every right (error 5,
`lab_lock_opens_under_a_system_dacl`). The lock now has an explicit DACL (SYSTEM, Administrators) and is opened with
SYNCHRONIZE | MUTEX_MODIFY_STATE only; no such line in host.log since the install.

Machine-to-machine: from an isolated guest (standard user) TCP to the other isolated machine, its host address, the
shared gateway and its own host address all failed; its only default route is the relay's adapter. Shared to
isolated was not measured: only one 4 GB machine fit next to another agent's, and a disposable can't move to the
shared network (it is deleted when it stops). Forwarding is disabled on every vEthernet interface.
