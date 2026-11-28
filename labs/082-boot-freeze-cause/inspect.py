"""Lab 082: what the processors of a frozen machine are doing.

inspect.py save <system-id> <file.vmrs>   pauses the running compute system and saves its state to the file
inspect.py read <file.vmrs> [frames]      per virtual processor: RIP, RSP, RFLAGS.IF, CR8 (IRQL), kernel or user,
                                          the image each RIP falls in, and an unwound stack when possible

Reads the saved state with the Windows SDK's vmsavedstatedumpprovider.dll (no symbols are downloaded).
"""
import ctypes, json, os, sys
from ctypes import wintypes as W

SDK_DLL = r'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\vmsavedstatedumpprovider.dll'


def hcs_run(hcs, call, what):
    op = hcs.HcsCreateOperation(None, None)
    hr = call(op)
    doc = ctypes.c_wchar_p()
    if hr >= 0:
        hr = hcs.HcsWaitForOperationResult(op, 600000, ctypes.byref(doc))
    hcs.HcsCloseOperation(op)
    print(f'{what}: hr=0x{hr & 0xffffffff:08X} {doc.value or ""}', flush=True)
    return hr


def save(system_id, path):
    hcs = ctypes.WinDLL('computecore.dll')
    hcs.HcsCreateOperation.restype = ctypes.c_void_p
    hcs.HcsCreateOperation.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
    hcs.HcsWaitForOperationResult.argtypes = [ctypes.c_void_p, W.DWORD, ctypes.POINTER(ctypes.c_wchar_p)]
    hcs.HcsCloseOperation.argtypes = [ctypes.c_void_p]
    hcs.HcsOpenComputeSystem.argtypes = [W.LPCWSTR, W.DWORD, ctypes.POINTER(ctypes.c_void_p)]
    for f in ('HcsPauseComputeSystem', 'HcsSaveComputeSystem'):
        getattr(hcs, f).argtypes = [ctypes.c_void_p, ctypes.c_void_p, W.LPCWSTR]
    hcs.HcsGrantVmAccess.argtypes = [W.LPCWSTR, W.LPCWSTR]
    h = ctypes.c_void_p()
    hr = hcs.HcsOpenComputeSystem(system_id, 0x10000000, ctypes.byref(h))
    if hr < 0:
        sys.exit(f'open: 0x{hr & 0xffffffff:08X}')
    path = os.path.abspath(path)
    open(path, 'wb').close()
    print('grant:', hex(hcs.HcsGrantVmAccess(system_id, path) & 0xffffffff))
    hcs_run(hcs, lambda op: hcs.HcsPauseComputeSystem(h, op, None), 'pause')
    opts = json.dumps({'SaveType': 'ToFile', 'SaveStateFilePath': path})
    if hcs_run(hcs, lambda op: hcs.HcsSaveComputeSystem(h, op, opts), 'save') < 0:
        hcs_run(hcs, lambda op: hcs.HcsSaveComputeSystem(h, op, json.dumps({'SaveType': 'ToFile'})), 'save (runtime state file)')


class Reg(ctypes.Structure):
    _fields_ = [('lo', ctypes.c_uint64), ('hi', ctypes.c_uint64), ('pad', ctypes.c_uint64 * 2)]


class DosImage(ctypes.Structure):
    _fields_ = [('PdbName', ctypes.c_char_p), ('ImageBaseAddress', ctypes.c_uint64), ('ImageSize', W.DWORD), ('Timestamp', ctypes.c_uint32)]


class ModuleInfo(ctypes.Structure):
    _fields_ = [('ProcessImageName', ctypes.c_char_p), ('Image', DosImage)]


REG = {'rax': 0, 'rcx': 1, 'rdx': 2, 'rbx': 3, 'rsp': 4, 'rbp': 5, 'rip': 16, 'rflags': 17, 'cr0': 44, 'cr2': 45, 'cr3': 46, 'cr8': 48}


def read(path, frames=24):
    d = ctypes.WinDLL(SDK_DLL)
    h = ctypes.c_void_p()
    hr = d.LoadSavedStateFile(W.LPCWSTR(os.path.abspath(path)), ctypes.byref(h))
    if hr < 0:
        sys.exit(f'load: 0x{hr & 0xffffffff:08X}')
    n = ctypes.c_uint32()
    d.GetVpCount(h, ctypes.byref(n))
    print('vps:', n.value)
    regs = {}
    for vp in range(n.value):
        r = {}
        for name, rid in REG.items():
            v = Reg()
            if d.GetRegisterValue(h, vp, rid, ctypes.byref(v)) >= 0:
                r[name] = v.lo
        k = W.BOOL()
        d.InKernelSpace(h, vp, ctypes.byref(k))
        r['kernel'] = bool(k.value)
        regs[vp] = r
        print(f"vp{vp}: rip={r.get('rip', 0):016x} rsp={r.get('rsp', 0):016x} IF={(r.get('rflags', 0) >> 9) & 1} "
              f"cr8(irql)={r.get('cr8')} kernel={r['kernel']} rcx={r.get('rcx', 0):x} rdx={r.get('rdx', 0):x}", flush=True)

    def vread(vp, va, size):
        out = b''
        while len(out) < size:
            pa = ctypes.c_uint64()
            cur = va + len(out)
            if d.GuestVirtualAddressToPhysicalAddress(h, vp, ctypes.c_uint64(cur), ctypes.byref(pa), None) < 0:
                return None
            chunk = min(size - len(out), 0x1000 - (cur & 0xfff))
            buf = ctypes.create_string_buffer(chunk)
            if d.ReadGuestPhysicalAddress(h, ctypes.c_uint64(pa.value), buf, chunk, None) < 0:
                return None
            out += buf.raw
        return out

    images = {}
    not_mz = set()

    def u32(b, o):
        return int.from_bytes(b[o:o + 4], 'little')

    def image_of(vp, addr):
        for base, img in images.items():
            if base <= addr < base + img['size']:
                return img
        page = addr & ~0xfff
        for _ in range(0x2000):
            if page in not_mz:
                page -= 0x1000
                continue
            head = vread(vp, page, 0x400)
            if head and head[:2] == b'MZ':
                pe = u32(head, 0x3c)
                if pe < 0x3c0 and head[pe:pe + 4] == b'PE\0\0':
                    opt = pe + 24
                    size = u32(head, opt + 56)
                    exp_rva, exp_size = u32(head, opt + 112), u32(head, opt + 116)
                    name, exports = '?', []
                    blob = vread(vp, page + exp_rva, exp_size) if exp_rva and exp_size < 0x200000 else None
                    if blob:
                        at = lambda rva: rva - exp_rva
                        nfun, nnames = u32(blob, 20), u32(blob, 24)
                        afun, anames, aord = u32(blob, 28), u32(blob, 32), u32(blob, 36)
                        name = blob[at(u32(blob, 12)):].split(b'\0')[0].decode(errors='replace')
                        for i in range(nnames):
                            o = int.from_bytes(blob[at(aord) + 2 * i:at(aord) + 2 * i + 2], 'little')
                            n = blob[at(u32(blob, at(anames) + 4 * i)):].split(b'\0')[0].decode(errors='replace')
                            exports.append((u32(blob, at(afun) + 4 * o), n))
                    exports.sort()
                    img = {'name': name, 'size': size, 'base': page, 'exports': exports}
                    images[page] = img
                    return img if addr < page + size else None
            not_mz.add(page)
            page -= 0x1000
        return None

    def symbol(vp, addr):
        img = image_of(vp, addr)
        if not img:
            return None
        rva = addr - img['base']
        best = None
        for e in img['exports']:
            if e[0] <= rva:
                best = e
            else:
                break
        return f"{img['name']}!{best[1]}+0x{rva - best[0]:x}" if best else f"{img['name']}+0x{rva:x}"

    for vp, r in regs.items():
        print(f"vp{vp}: rip = {symbol(vp, r['rip'])}", flush=True)
        stack = vread(vp, r['rsp'], 0x600) or b''
        frames_seen = []
        for i in range(0, len(stack), 8):
            q = int.from_bytes(stack[i:i + 8], 'little')
            if 0xFFFFF80000000000 <= q < 0xFFFFF90000000000:
                s = symbol(vp, q)
                if s and '+0x0' != s[-4:]:
                    frames_seen.append(f'  rsp+0x{i:03x}: {s}')
        print('\n'.join(frames_seen[:40]), flush=True)

    found = []
    CB = ctypes.WINFUNCTYPE(W.BOOL, ctypes.c_void_p, ctypes.POINTER(DosImage))

    def on_image(_ctx, info):
        i = info.contents
        found.append((i.PdbName.decode(errors='replace') if i.PdbName else '?', i.ImageBaseAddress, i.ImageSize, i.Timestamp))
        return False
    cb = CB(on_image)
    rips = [r['rip'] for r in regs.values() if r.get('kernel')]
    if rips:
        addrs = (ctypes.c_uint64 * len(rips))(*rips)
        hr = d.ScanMemoryForDosImages(h, 0, ctypes.c_uint64(0xFFFFF80000000000), ctypes.c_uint64(0xFFFFF8FFFFFFFFFF), None, cb, addrs, len(rips))
        print(f'scan: hr=0x{hr & 0xffffffff:08X}, {len(found)} images', flush=True)
    for vp, r in regs.items():
        hit = [f for f in found if f[1] <= r.get('rip', 0) < f[1] + f[2]]
        where = f'{hit[0][0]}+0x{r["rip"] - hit[0][1]:x}' if hit else 'no image'
        print(f'vp{vp}: rip in {where}', flush=True)
    mods = (ModuleInfo * len(found))(*[ModuleInfo(b'', DosImage(f[0].encode(), f[1], f[2], f[3])) for f in found])
    d.CallStackUnwind.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.POINTER(ModuleInfo), W.DWORD, ctypes.c_uint32, ctypes.POINTER(ctypes.c_wchar_p)]
    for vp in regs:
        s = ctypes.c_wchar_p()
        hr = d.CallStackUnwind(h, vp, mods, len(found), frames, ctypes.byref(s))
        print(f'--- vp{vp} stack (hr=0x{hr & 0xffffffff:08X}):\n{s.value or ""}', flush=True)
    with open(os.path.abspath(path) + '.images.json', 'w', encoding='utf-8') as f:
        json.dump({'regs': regs, 'images': found}, f, indent=1)


if __name__ == '__main__':
    if sys.argv[1] == 'save':
        save(sys.argv[2], sys.argv[3])
    else:
        read(sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 24)
