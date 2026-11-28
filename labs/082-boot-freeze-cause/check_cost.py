"""Lab 082: what the boot-configuration check costs after a hard power-off, apart from the rest of a start.

check_cost.py <machine> [rounds]   each round: start, 25 s, power off, 3 s (as run.py), then times `hcs repair-off`
(attach, read the BCD, detach) and the start that follows (which then skips the check)
"""
import json, os, statistics, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
EXE = os.path.join(HERE, '..', '..', 'app', 'host', 'target', 'debug', 'gpuvm-host.exe')
VM, ROUNDS = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 5


def hcs(*a):
    t = time.time()
    out = subprocess.run([EXE, 'hcs', *a], capture_output=True, text=True).stdout.strip().splitlines()
    return round((time.time() - t) * 1000), (json.loads(out[-1]) if out else {})


checks, starts = [], []
hcs('start', r'C:\GpuVM', VM)
for i in range(ROUNDS):
    time.sleep(25)
    hcs('off', r'C:\GpuVM', VM)
    time.sleep(3)
    check_ms, r = hcs('repair-off', r'C:\GpuVM', VM)
    start_ms, s = hcs('start', r'C:\GpuVM', VM)
    checks.append(check_ms)
    starts.append(start_ms)
    print(f'round {i + 1}: check {check_ms} ms {r.get("error", "")}, start without it {start_ms} ms {s.get("error", "")}', flush=True)
time.sleep(25)
hcs('off', r'C:\GpuVM', VM)
print(f'check median {statistics.median(checks)} ms max {max(checks)}; start median {statistics.median(starts)} ms max {max(starts)}')
