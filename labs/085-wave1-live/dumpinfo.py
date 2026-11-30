"""Prints a minidump's exception (code, address, module + offset) and the faulting thread's stack words that fall in
known modules, without a debugger.  Usage: python -I dumpinfo.py <file.dmp>"""
import struct
import sys

data = open(sys.argv[1], "rb").read()
sig, ver, nstreams, dir_rva = struct.unpack_from("<IIII", data, 0)
assert sig == 0x504D444D, "not a minidump"
streams = {}
for i in range(nstreams):
    stype, size, rva = struct.unpack_from("<III", data, dir_rva + 12 * i)
    streams[stype] = (size, rva)


def utf16_at(rva):
    n = struct.unpack_from("<I", data, rva)[0]
    return data[rva + 4 : rva + 4 + n].decode("utf-16-le")


modules = []
if 4 in streams:
    _, rva = streams[4]
    n = struct.unpack_from("<I", data, rva)[0]
    for i in range(n):
        base, size, _chk, _ts, name_rva = struct.unpack_from("<QIIII", data, rva + 4 + 108 * i)
        modules.append((base, size, utf16_at(name_rva).rsplit("\\", 1)[-1]))


def where(addr):
    for base, size, name in modules:
        if base <= addr < base + size:
            return f"{name}+0x{addr - base:x}"
    return f"0x{addr:x}"


memory = []
if 5 in streams:  # MemoryListStream
    _, rva = streams[5]
    n = struct.unpack_from("<I", data, rva)[0]
    for i in range(n):
        start, size, mrva = struct.unpack_from("<QII", data, rva + 4 + 16 * i)
        memory.append((start, size, mrva))

if 6 in streams:
    _, rva = streams[6]
    tid = struct.unpack_from("<I", data, rva)[0]
    code, flags, rec, addr, nparams = struct.unpack_from("<IIQQI", data, rva + 8)
    params = struct.unpack_from("<15Q", data, rva + 8 + 32)[:nparams]
    print(f"thread {tid}: exception 0x{code:08x} at {where(addr)} params {[hex(p) for p in params]}")
    ctx_size, ctx_rva = struct.unpack_from("<II", data, rva + 8 + 152)
    rsp = struct.unpack_from("<Q", data, ctx_rva + 0x98)[0]
    rip = struct.unpack_from("<Q", data, ctx_rva + 0xF8)[0]
    print(f"rip {where(rip)} rsp 0x{rsp:x}")
    for start, size, mrva in memory:
        if start <= rsp < start + size:
            off = rsp - start
            hits = 0
            for k in range(off, min(size, off + 0x4000), 8):
                v = struct.unpack_from("<Q", data, mrva + k)[0]
                w = where(v)
                if not w.startswith("0x"):
                    print(f"  [rsp+0x{k - off:x}] {w}")
                    hits += 1
                    if hits > 40:
                        break
print("modules:", ", ".join(m[2] for m in modules[:60]))
