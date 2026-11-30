# Lab 087: the host-address filter's refused permit, and the relay's "no answer" rounds

Follows labs 085 and 086. Windows 10 19045, shell elevated, run while an e2e pass was creating and deleting
machines. Nothing installed, no machine created by the lab, GpuVM's filters and service untouched.

## 1. `add the shared network's address filter failed (0x80320002)`

The installed build logged it on every address change and at every service start (inside "relay: couldn't check old
filters"). 0x80320002 is `FWP_E_CONDITION_NOT_FOUND`: a filter names a condition its layer doesn't have.

`wfpfields/` (every filter it adds is in a dynamic session and a transaction it aborts):

- `wfpfields try`, the host-address filters as the build made them, on TEST-NET addresses and a LUID no adapter has:

  | Filter at ALE_AUTH_RECV_ACCEPT_V4 | Windows' answer |
  |---|---|
  | block: remote address x2, flags not loopback | 0x00000000 |
  | permit: the same + IP_PHYSICAL_ARRIVAL_INTERFACE x2 (the build's) | **0x80320002** |
  | permit: the same + IP_ARRIVAL_INTERFACE x2 | 0x00000000 |
  | permit: the same + IP_NEXTHOP_INTERFACE x2 | 0x00000000 |
  | permit: the same + IP_LOCAL_INTERFACE x2 | 0x00000000 |

- `wfpfields fields` (FwpmLayerGetByKey0): IP_PHYSICAL_ARRIVAL_INTERFACE is a field of IPFORWARD_V4 only. ALE
  receive/accept (39 fields), ALE flow established, inbound transport, inbound IP packet and ALE connect don't have it.

What the failure left: the block went in its own transaction first, so it was always installed; only the permit was
missing. `netsh wfp show filters` during the e2e: in GpuVM's sublayer the shared adapter's 9 filters, the isolated
adapter's 8, and the host-address block `...c0f002` with one condition per host address (all 5 non-loopback IPv4
addresses of the moment) and FLAGS none-set IS_LOOPBACK, hard (action right cleared), weight 14. No `...c0f003`
permit. So the PC was never without the block.

Fix: the permit is removed (no field at that layer tells which network a translated connection came from). The block goes in alone, in one transaction. `cargo test lab_hairpin_filter_is_accepted
-- --ignored` adds it exactly as `put_hairpin` builds it, with this PC's addresses (6 conditions), under a lab key in
an aborted transaction: accepted.

Not re-measured here: a guest's connection against the block (lab 085 did it with the same filter; this lab couldn't
create machines).

## 2. `relay: no router, hop or STUN answer` and `the router gave no public address`

Steady state, `cargo test lab_wan_discovery -- --ignored` (as lab 086): NAT-PMP 767 ms, PCP 1031 ms, UPnP 1522 ms,
no answer from this router to any of them; STUN 13 and 31 ms, both servers the same public address; one uplink, depth
4 (traces `in in in in pub in pub dst dst dst` and `in in in in pub in in pub pub pub`). Service order gives Probe
after 3.6 s. The public address itself was refused by the probe (3.1 s). New network: 20/20 allowed, depth after
330 ms. Bursts 20/20, 20/20, 50/50, 50/50. So "the router gave no public address" is this network's normal state:
the hop probe protects, and STUN is not asked because the order is router, then probe, then STUN only if both fail.

The "no answer" rounds: `cargo test lab_wan_watch -- --ignored` samples every 200 ms what a round sees, and asks
calibration and STUN on each change. During the e2e:

```
1795999907.4 gateways=1 uplinks=1 egress=Some(18) ping=Reached stun_dns=2   -> depths [4], stun ok ok
1795999954.2 gateways=0 uplinks=0 egress=None ping=- stun_dns=0              -> depths [], stun "no DNS answer" x2
1795999959.2 gateways=0 uplinks=0 egress=None ping=- stun_dns=2              -> depths [], stun "no default route" x2
1795999960.9 gateways=1 uplinks=1 egress=Some(18) ping=Reached stun_dns=2   -> depths [4], stun ok ok
```

The service logged "no router, hop or STUN answer" at 1795999955 and "the router gave no public address" at
1795999965. The PC had no default route for about 7 s, so every method failed at once; nothing in the relay's methods
is broken.

Why the route went: the System log shows the Ethernet adapter (Intel I219-V, e1dexpress) losing its link (event 27)
at 19:52:34 and getting it back (event 32) 3 s later; the Default Switch and GpuVM adapters re-initialise right after
(ICS following its public adapter). Over the last 8 hours: 37 link drops, **every one of them 0-18 s after GpuVM
deleted an isolated machine's network** (Hyper-V-VmSwitch event 62 "GpuVM.<hash> successfully deleted"); 37 of 49
such deletions were followed by a drop; no drop without a deletion before it. Each Nothing round in host.log is 1 s
after one of those drops. The cause inside Windows (why deleting an Internal switch resets the physical NIC's link)
is not known yet.

Fix in the relay: a round with no uplink is now `Offline`, not `Nothing`: nothing is asked, the log says there is no
default route, and new flows wait (up to 8 s) for the depth as on a new network instead of being walked hop by hop
and possibly refused once the route is back but the round hasn't run again.
