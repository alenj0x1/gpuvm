# Lab 089: does NVIDIA's "low latency boost" (NvAPI_D3D_SetSleepMode on a D3D11 device) keep this PC's GPU at full
# clocks while the machine streams? Holds a device with boost on for --seconds, then exits (the request ends with it).
import argparse, ctypes, time
from ctypes import c_void_p, c_uint32, c_uint8, byref, POINTER

ap = argparse.ArgumentParser()
ap.add_argument("--seconds", type=int, default=300)
ap.add_argument("--off", action="store_true", help="hold the device without boost (control)")
a = ap.parse_args()

d3d11 = ctypes.WinDLL("d3d11")
dev, ctx, fl = c_void_p(), c_void_p(), c_uint32()
hr = d3d11.D3D11CreateDevice(None, 1, None, 0, None, 0, 7, byref(dev), byref(fl), byref(ctx))
assert hr == 0, hex(hr & 0xFFFFFFFF)

nv = ctypes.WinDLL("nvapi64")
qi = nv.nvapi_QueryInterface
qi.restype = c_void_p
qi.argtypes = [c_uint32]
init = ctypes.WINFUNCTYPE(ctypes.c_int)(qi(0x0150E828))
set_sleep = ctypes.WINFUNCTYPE(ctypes.c_int, c_void_p, c_void_p)(qi(0xAC1CA9E0))
print("init", init())

class Params(ctypes.Structure):
    _fields_ = [("version", c_uint32), ("lowLatency", c_uint8), ("boost", c_uint8), ("pad", c_uint8 * 2),
                ("minimumIntervalUs", c_uint32), ("markers", c_uint8), ("minQueue", c_uint8), ("rsvd", c_uint8 * 30)]

p = Params()
p.version = ctypes.sizeof(Params) | (1 << 16)
p.boost = 0 if a.off else 1
print("size", ctypes.sizeof(Params), "SetSleepMode", set_sleep(dev, ctypes.addressof(p)), "boost", p.boost, flush=True)
time.sleep(a.seconds)
