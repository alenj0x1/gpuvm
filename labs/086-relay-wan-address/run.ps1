# What protects isolated machines from this network's routers: which layer the relay uses (router, hop probe,
# STUN), what each method answered and how long it took, and how the hop probe does one at a time and in bursts.
# Only sends packets (to the default gateway, to two STUN servers, and pings to public services); installs nothing.
#   pwsh -NoProfile -File labs/086-relay-wan-address/run.ps1 [-Concurrency]
# Public addresses are printed redacted. -Concurrency also measures how many pings get answers when sent at once.
param([switch]$Concurrency)
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '..\..\app\host\Cargo.toml'
$out = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force $out | Out-Null
$log = Join-Path $out ("run-{0:yyyyMMdd-HHmmss}.txt" -f (Get-Date))
$filter = if ($Concurrency) { 'hcs::wan::tests::lab_' } else { 'hcs::wan::tests::lab_wan_discovery' }
cargo test --manifest-path $manifest $filter -- --ignored --nocapture --test-threads 1 2>&1 |
    Where-Object { $_ -notmatch '^\s*(Compiling|Finished|Running)|filtered out|^$' } | Tee-Object $log
