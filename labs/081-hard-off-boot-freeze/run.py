import json, subprocess, sys, time

EXE = r'C:\Program Files\GpuVM\gpuvm-host.exe'
ROOT = r'C:\GpuVM'
PIPE = r'\\.\pipe\gpuvm-agent'
VM = sys.argv[1]
BOOTS = int(sys.argv[2]) if len(sys.argv) > 2 else 9
MODE = sys.argv[3] if len(sys.argv) > 3 else 'hard'

def hcs(*args):
    out = subprocess.run([EXE, 'hcs', *args], capture_output=True, text=True, encoding='utf-8').stdout.strip().splitlines()
    return json.loads(out[-1]) if out else {}

def agent(method, params, timeout):
    pipe = open(PIPE, 'r+b', buffering=0)
    req = {'id': 'q', 'cmd': 'Invoke-GpuVMAgent', 'args': {'Name': VM, 'Method': method, 'Params': params, 'TimeoutSec': timeout}}
    pipe.write((json.dumps(req) + '\n').encode())
    line = b''
    while not line.endswith(b'\n'):
        line += pipe.read(1)
    pipe.close()
    return (json.loads(line).get('data') or [{}])[0]

def state():
    return hcs('state', ROOT, VM).get('result', {}).get('state')

hung, up = 0, None
for b in range(1, BOOTS + 1):
    if MODE == 'clean' and up is not None:
        agent('sys.power', {'action': 'shutdown'}, 10)
        for _ in range(60):
            if state() == 'Off':
                break
            time.sleep(2)
        print(f'  clean shutdown -> {state()}', flush=True)
    hcs('off', ROOT, VM)
    time.sleep(3)
    t0 = time.time()
    hcs('start', ROOT, VM)
    up = None
    while time.time() - t0 < 90:
        if agent('sys.info', {}, 3).get('ok') is True:
            up = round(time.time() - t0)
            break
        time.sleep(1)
    hung += up is None
    print(f'boot {b}: agent up at {up} s', flush=True)
hcs('off', ROOT, VM)
print('hung boots:', hung, 'of', BOOTS)
