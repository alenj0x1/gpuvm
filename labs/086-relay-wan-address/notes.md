# Lab 086: the relay and this network's public address (router hairpin)

Follows labs 070-073 (the relay) and 085. Windows 10 19045, one default gateway, no machines created, nothing
installed. `run.ps1` runs the ignored tests `lab_wan_discovery` (and `lab_ping_concurrency` with `-Concurrency`) in
`app/host/src/hcs/wan.rs`; raw output goes to `out/` (not committed). Public addresses are printed redacted.

## The gap

An isolated machine's flow to the LAN router's public (WAN) address passed `is_public`: a router with port forwards
and NAT hairpin would send it back into the LAN.

## How the relay decides now (wan.rs)

- **Depth per uplink**: every interface with a default-like route traces two references (1.1.1.1, 8.8.8.8) from its
  own source address. Its depth is the number of hops before the first router with a public address.
- **Hop probe, for every new destination wherever a depth is known**: pings with TTL depth..depth+3 out of the flow's
  own uplink, each 40 ms after the previous and skipped once decided. Any "time exceeded" proves no router of this
  network owns the destination (allowed, 10 min). The destination answering at the depth means it is inside
  (refused, 60 s). Nothing at all means unsure: asked once more after 1 s, then refused for 3 s.
- **Addresses on top**: the gateways' answers (NAT-PMP, then PCP MAP deleted at once, then UPnP IGD with SSDP,
  description and control URLs only from the gateway) are refused whatever the probe says. STUN is asked only when
  the router gave nothing and no uplink has a depth; every address it gives is refused.
- **No depth on the flow's uplink**: the router's or STUN's addresses are what protects; with none of those, every
  hop is walked and whatever can't be told is refused.
- **New network**: the depths are published as soon as calibration ends, before the router is asked. A flow waits
  (up to 8 s) for its uplink's depth, or for the whole round when that uplink gets none.
- **One ping budget** for everything (probes, walks, calibration): at most 8 in flight, a token bucket of 40/s.
  Flows to the same destination share one probe.
- Refreshed on route/address changes (1 s settle; a changed network drops addresses, depths and remembered
  decisions first) and every 5 min (1 min when nothing worked). Discovery runs on its own thread.

## Results on this PC (two runs)

| Method | Time | Answer |
|---|---|---|
| NAT-PMP | ~755 ms | none (no answer to 2 tries) |
| PCP | ~1015 ms | none (incl. the delete) |
| UPnP IGD | ~1505 ms | none (no SSDP answer from the gateway) |
| STUN (each server) | 7-30 ms | public address (redacted); both servers agree |

- One uplink, depth 4. Reference traces: `in in in in pub in pub dst dst dst` and `in in in in pub in in pub pub pub`.
  Calibration takes ~250-370 ms within the budget. Layer: **Probe** (the round ends after ~3.6 s, mostly router
  timeouts).
- This network's public address (from STUN): the relay's decision **refused** it in ~2.7 s (unsure twice). Full
  trace `in in in * * * * * * *`: hop 4 owns it and doesn't answer pings to itself.
- New network, 20 flows arriving before the depth: depth known after 308-365 ms; **20/20 allowed**, flow wait
  median ~0.7 s, max 1.5-1.9 s.

| Burst (distinct public destinations, all at once) | Allowed | Total | Flow wait median / max | Pings |
|---|---|---|---|---|
| 20 | 20/20, 20/20, 20/20, 20/20 | 573-780 ms | 81-101 / 562-780 ms | 30-39 |
| 50 | 50/50, 50/50, 50/50, 50/50 | 2.4-4.0 s | 536-749 / 2351-4021 ms | 102-165 |

### Earlier designs, for the record

- TTL 1..10 for every destination: one at a time 20/20, but 13.5 s in all; a burst of 20 allowed only 8/20.
- `lab_ping_concurrency`: routers rate-limit "time exceeded" (10 pings at once: 5/5 TTL-1 answers; 40 at once:
  1/20), and above ~40 in flight even echo replies stop. That is where the 8-in-flight budget comes from.
- 4 hops from the depth without the shared budget: 20/20 in a burst of 20, but nothing kept larger bursts under the
  routers' limits.

## Limits left

- On this network the router answers none of the three protocols, so the router path is untested live here (unit
  tests only, with sample packets and hostile inputs).
- A refusal can still be wrong: when none of the 4 hops at and past the depth answer, on two tries 1 s apart. That
  happens with rate limits beyond what the budget avoids, or ISP routers that drop those pings. It is retried after
  3 s. Bursts larger than 50, or several machines bursting at once, were not measured; they queue on the budget, and
  a flow that waits more than 8 s is refused.
- Flows wait: up to ~0.7 s median on a new network, and up to 4 s in a burst of 50 (TCP's own retries cover it, but
  a page with many new destinations loads slower in the first seconds).
- An uplink whose hops never answer gets no depth: flows on it rely on the router's or STUN's addresses alone. A
  second public address there (static block, multi-WAN behind it) would not be caught.
- The probe trusts "time exceeded" from any router at or past the depth. If a destination's path has more private
  hops than the references' path on the same uplink, the deeper ones are not checked.
- The depth comes from two fixed reference addresses. If both are blocked or routed differently, the uplink gets no
  depth (see above).
- Not yet run: the live end-to-end check with an isolated machine (a flow to the public address refused, normal
  browsing unaffected).
