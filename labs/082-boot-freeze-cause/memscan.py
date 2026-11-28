"""Lab 082: counts byte patterns (ASCII and UTF-16) in a saved machine's guest memory.

memscan.py <file.vmrs> <pattern> [<pattern>...]   prints, per pattern, the hits and a few surrounding strings
"""
import ctypes, os, sys
from ctypes import wintypes as W

SDK_DLL = r'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\vmsavedstatedumpprovider.dll'


class Chunk(ctypes.Structure):
    _fields_ = [('GuestPhysicalStartPageIndex', ctypes.c_uint64), ('PageCount', ctypes.c_uint64)]


d = ctypes.WinDLL(SDK_DLL)
h = ctypes.c_void_p()
if d.LoadSavedStateFile(W.LPCWSTR(os.path.abspath(sys.argv[1])), ctypes.byref(h)) < 0:
    sys.exit('load failed')
page, count = ctypes.c_uint64(), ctypes.c_uint64(0)
d.GetGuestPhysicalMemoryChunks(h, ctypes.byref(page), None, ctypes.byref(count))
chunks = (Chunk * count.value)()
d.GetGuestPhysicalMemoryChunks(h, ctypes.byref(page), chunks, ctypes.byref(count))
pats = []
for p in sys.argv[2:]:
    pats += [(p + ' (ascii)', p.encode('latin-1')), (p + ' (utf16)', p.encode('utf-16-le'))]
hits = {n: [] for n, _ in pats}
STEP = 1 << 20
buf = ctypes.create_string_buffer(STEP + 256)
for c in chunks:
    start, end = c.GuestPhysicalStartPageIndex * page.value, (c.GuestPhysicalStartPageIndex + c.PageCount) * page.value
    gpa = start
    while gpa < end:
        n = min(STEP + 256, end - gpa)
        got = ctypes.c_uint32()
        if d.ReadGuestPhysicalAddress(h, ctypes.c_uint64(gpa), buf, n, ctypes.byref(got)) >= 0:
            data = buf.raw[:got.value]
            for name, pat in pats:
                i = data.find(pat)
                while i != -1 and i < STEP:
                    if len(hits[name]) < 2000:
                        ctx = data[max(0, i - 48):i + 96]
                        hits[name].append((gpa + i, ctx))
                    i = data.find(pat, i + 1)
        gpa += STEP
for name, hs in hits.items():
    print(f'{name}: {len(hs)} hits')
    for gpa, ctx in hs[:4]:
        text = ctx.replace(b'\0', b'').decode('latin-1', errors='replace')
        print(f'  {gpa:#x}: {"".join(ch if 32 <= ord(ch) < 127 else "." for ch in text)}')
