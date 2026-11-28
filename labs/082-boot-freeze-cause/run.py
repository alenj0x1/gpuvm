"""Lab 082: what freezes one start in three after a hard power-off.

run.py <machine> <boots> [hard|clean] [--exe <gpuvm-host.exe>] [--no-agent] [--keep-frozen]

Each boot: power-off (hard: `hcs off` while Windows runs; clean: `sys.power shutdown` first), start, then for 60 s
read every second the processors' runtime (HCS statistics) and whether the agent answers `sys.info`. A boot is
`good` when the agent answers for 25 s and the processors keep running, `frozen` when they gain under 0.02 s in
10 s after the agent was seen (or after 20 s): a slow boot on a busy host crawls at 0.02-0.1 s/s, Windows RE waiting
at its screen gains 0.00-0.01 s in 10 s. --keep-frozen stops at the first frozen boot and leaves it running (for
inspect.py). Raw timelines go to out/<stamp>.jsonl. Run elevated with GpuVM's service running.
"""
import json, os, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = r'C:\GpuVM'
PIPE = r'\\.\pipe\gpuvm-agent'

args = sys.argv[1:]
VM = args[0]
BOOTS = int(args[1]) if len(args) > 1 else 9
MODE = args[2] if len(args) > 2 and not args[2].startswith('--') else 'hard'
EXE = args[args.index('--exe') + 1] if '--exe' in args else os.path.join(HERE, '..', '..', 'app', 'host', 'target', 'debug', 'gpuvm-host.exe')
# The machine's agent is turned off: a boot is judged by its processors alone (good once they still run at 40 s).
NO_AGENT = '--no-agent' in args
WATCH = 90
env = dict(os.environ)


def hcs(*a):
    p = subprocess.run([EXE, 'hcs', *a], capture_output=True, text=True, encoding='utf-8', env=env)
    lines = p.stdout.strip().splitlines()
    try:
        return json.loads(lines[-1]) if lines else {}
    except ValueError:
        return {'ok': False, 'error': p.stdout[-300:]}


def agent(method, params, timeout):
    try:
        pipe = open(PIPE, 'r+b', buffering=0)
    except OSError as e:
        return {'ok': False, 'error': str(e)}
    req = {'id': 'q', 'cmd': 'Invoke-GpuVMAgent', 'args': {'Name': VM, 'Method': method, 'Params': params, 'TimeoutSec': timeout}}
    pipe.write((json.dumps(req) + '\n').encode())
    line = b''
    while not line.endswith(b'\n'):
        c = pipe.read(4096)
        if not c:
            break
        line += c
    pipe.close()
    try:
        reply = json.loads(line)
    except ValueError:
        return {'ok': False, 'error': line[-200:].decode(errors='replace')}
    return (reply.get('data') or [reply])[0]


def runtime():
    r = hcs('props', ROOT, VM)
    try:
        return r['result']['Statistics']['Processor']['TotalRuntime100ns'] / 1e7
    except (KeyError, TypeError):
        return None


def state():
    return hcs('state', ROOT, VM).get('result', {}).get('state')


os.makedirs(os.path.join(HERE, 'out'), exist_ok=True)
stamp = time.strftime('%Y%m%d-%H%M%S')
out = open(os.path.join(HERE, 'out', f'{stamp}-{VM}-{MODE}.jsonl'), 'a', encoding='utf-8')
counts = {'good': 0, 'frozen': 0, 'other': 0}
first = True
for b in range(1, BOOTS + 1):
    if MODE == 'clean' and not first:
        agent('sys.power', {'action': 'shutdown'}, 10)
        for _ in range(90):
            if state() == 'Off':
                break
            time.sleep(1)
    first = False
    hcs('off', ROOT, VM)
    time.sleep(3)
    t0 = time.time()
    started = hcs('start', ROOT, VM)
    start_s = round(time.time() - t0, 1)
    if not started.get('ok'):
        print(f'boot {b}: start failed {started}', flush=True)
        counts['other'] += 1
        continue
    timeline, seen, verdict = [], None, None
    while time.time() - t0 < start_s + WATCH:
        t = round(time.time() - t0, 1)
        rt = runtime()
        a = agent('sys.info', {}, 2) if not NO_AGENT else {}
        ok = a.get('ok') is True
        if ok and seen is None:
            seen = t
        timeline.append((t, rt, ok))
        old = [x for x in timeline if t - x[0] >= 10 and x[1] is not None]
        if rt is not None and old and (seen is not None or t > 20) and rt - old[-1][1] < 0.02:
            verdict = 'frozen'
            break
        if (seen is not None and ok and t - seen >= 25) or (NO_AGENT and t >= 40):
            verdict = 'good'
            break
        time.sleep(max(0, 1 - (time.time() - t0 - t)))
    verdict = verdict or 'other'
    counts[verdict] += 1
    rec = {'boot': b, 'mode': MODE, 'at': time.strftime('%H:%M:%S', time.localtime(t0)), 'startS': start_s,
           'startMs': started.get('result', {}).get('ms'), 'agentSeenS': seen, 'verdict': verdict, 'timeline': timeline}
    if verdict == 'frozen':
        rec['props'] = hcs('props', ROOT, VM, json.dumps({'PropertyTypes': ['Statistics', 'Memory', 'GuestConnection']}))
    out.write(json.dumps(rec) + '\n')
    out.flush()
    last = timeline[-1] if timeline else None
    print(f'boot {b}: {verdict} start {start_s} s (hcs {rec["startMs"]} ms), agent at {seen} s, cpu {last[1] if last else None} s at {last[0] if last else None} s', flush=True)
    if verdict == 'frozen' and '--keep-frozen' in args:
        print('left the frozen machine running', flush=True)
        sys.exit(0)
hcs('off', ROOT, VM)
print('result:', counts, flush=True)
