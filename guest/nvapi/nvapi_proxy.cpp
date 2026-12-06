/*
 * nvapi_proxy.cpp — forwarding nvapi64.dll for NVIDIA GPU-PV guests.
 *
 * Why this exists
 * ---------------
 * In a paravirtualized guest there is no NVIDIA kernel-mode driver: the
 * adapter is Microsoft's Virtual Render Device wearing the host GPU's name.
 * NVIDIA's real NVAPI (nvapi64_impl.dll) works through the paravirtualized
 * escape channel for nearly everything — enumeration, arch info, DRS, the
 * D3D11/D3D12 cubin entry points DLSS is built on — but it cannot map a
 * physical GPU to its WDDM adapter LUID, so two calls answer
 * NVAPI_NOT_SUPPORTED (-104):
 *
 *   NvAPI_GPU_GetLogicalGpuInfo          (0x842B066E)  used by _nvngx.dll
 *   NvAPI_GPU_GetAdapterIdFromPhysicalGpu (0x0FF07FDE)  used by nvngx_dlss.dll
 *
 * NGX treats either failure as "unsupported hardware" and DLSS never shows
 * up in games. This DLL is placed by GpuVM as System32\nvapi64.dll
 * with NVIDIA's stub kept beside it as nvapi64_orig.dll. Every
 * nvapi_QueryInterface(id) is forwarded to the original; only when the
 * original answers -104 to one of the two calls above does the proxy fill in
 * the answer itself, using the LUID of the caller's D3D device (captured from
 * the NvAPI_D3D11/D3D12_IsFatbinPTXSupported call NGX makes just before).
 * Using the device's own LUID matters: a GPU-PV guest can expose several
 * VRD adapters with the same name and different LUIDs.
 *
 * Nothing is logged unless an administrator sets the DWORD
 * HKLM\SOFTWARE\GpuVM\NvapiProxy\Trace: then %TEMP%\nvapi_proxy.log of the
 * account running the game gets init and emulated answers; 2 also logs every
 * interface id requested and the status of the GPU-identity calls listed in
 * g_watch (first calls and every failure). No shared folder is ever written.
 *
 * Based on App Sandbox's nvapi proxy (MIT, see LICENSE-APPSANDBOX.txt).
 *
 * Built as a plain Win32 DLL with a static CRT; exports only
 * nvapi_QueryInterface (see exports.def).
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dxgi1_6.h>
#include <d3d12.h>
#include <stdio.h>
#include <stdarg.h>
#include <string.h>
#include <intrin.h>

#pragma comment(lib, "advapi32.lib")

typedef int   NvAPI_Status;
typedef unsigned int NvU32;
typedef void *NvHandle;
#define NVAPI_OK             0
#define NVAPI_NOT_SUPPORTED  (-104)
#define NVAPI_MAX_PHYSICAL_GPUS 64
#define NVAPI_MAX_LOGICAL_GPUS  64
#define NVAPI_SHORT_STRING_MAX  64

#pragma pack(push, 8)
struct NV_LOGICAL_GPU_DATA_V1 {
    NvU32    version;
    void    *pOSAdapterId;                              /* LUID* */
    NvU32    physicalGpuCount;
    NvHandle physicalGpuHandles[NVAPI_MAX_PHYSICAL_GPUS];
    NvU32    reserved[8];
};
struct NV_GPU_ARCH_INFO_V2 {
    NvU32 version;
    NvU32 architecture;
    NvU32 implementation;
    NvU32 revision;
};
#pragma pack(pop)

typedef void *(__cdecl *QI_t)(NvU32);
typedef NvAPI_Status (__cdecl *GetLogicalGpuInfo_t)(NvHandle, NV_LOGICAL_GPU_DATA_V1 *);
typedef NvAPI_Status (__cdecl *EnumGPUs_t)(NvHandle *, NvU32 *);
typedef NvAPI_Status (__cdecl *IsFatbin_t)(IUnknown *, bool *);
typedef NvAPI_Status (__cdecl *GetAdapterId_t)(NvHandle, LUID *);
typedef NvAPI_Status (__cdecl *LogicalFromPhysical_t)(NvHandle, NvHandle *);
typedef NvAPI_Status (__cdecl *PhysicalFromLogical_t)(NvHandle, NvHandle *, NvU32 *);
typedef NvAPI_Status (__cdecl *GetArchInfo_t)(NvHandle, NV_GPU_ARCH_INFO_V2 *);
typedef NvAPI_Status (__cdecl *DriverAndBranch_t)(NvU32 *, char *);
typedef NvAPI_Status (__cdecl *Fwd6_t)(void *, void *, void *, void *, void *, void *);

/* Interface ids: https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h */
static const NvU32 ID_EnumPhysicalGPUs            = 0xE5AC921F;
static const NvU32 ID_EnumLogicalGPUs             = 0x48B3EA59;
static const NvU32 ID_GetLogicalGPUFromPhysicalGPU = 0xADD604D1;
static const NvU32 ID_GetPhysicalGPUsFromLogicalGPU = 0xAEA3FA32;
static const NvU32 ID_GetLogicalGpuInfo           = 0x842B066E;
static const NvU32 ID_GetAdapterIdFromPhysicalGpu = 0x0FF07FDE;
static const NvU32 ID_GPU_GetArchInfo             = 0xD8265D24;
static const NvU32 ID_SYS_GetDriverAndBranchVersion = 0x2926AAAD;
static const NvU32 ID_D3D11_IsFatbinPTXSupported  = 0x6086BD93;
static const NvU32 ID_D3D12_IsFatbinPTXSupported  = 0x70C07832;

static HMODULE g_orig;
static QI_t g_qi;
static GetLogicalGpuInfo_t   g_realGetLogicalGpuInfo;
static GetAdapterId_t        g_realGetAdapterId;
static IsFatbin_t            g_realIsFatbin11, g_realIsFatbin12;
static LogicalFromPhysical_t g_realLogicalFromPhysical;
static PhysicalFromLogical_t g_realPhysicalFromLogical;
static GetArchInfo_t         g_realGetArchInfo;
static DriverAndBranch_t     g_realDriverAndBranch;
static CRITICAL_SECTION    g_cs;
static int  g_trace;
static LUID g_deviceLuid;
static bool g_haveDeviceLuid;
static char g_syntheticLogical;
#define SYNTHETIC_LOGICAL ((NvHandle)&g_syntheticLogical)

/* Read-only calls with at most six integer or pointer arguments: safe to
   forward through a generic six-argument thunk on x64. */
struct Watch { NvU32 id; const char *name; void *real; volatile LONG calls; volatile LONG fails; };
static Watch g_watch[] = {
    { 0x0150E828, "NvAPI_Initialize" },
    { 0xE5AC921F, "NvAPI_EnumPhysicalGPUs" },
    { 0x48B3EA59, "NvAPI_EnumLogicalGPUs" },
    { 0xC33BAEB1, "NvAPI_GPU_GetGPUType" },
    { 0x2DDFB66E, "NvAPI_GPU_GetPCIIdentifiers" },
    { 0x1BE0B8E5, "NvAPI_GPU_GetBusId" },
    { 0xCEEE8E9F, "NvAPI_GPU_GetFullName" },
    { 0xC0599498, "NvAPI_GPU_GetMemoryInfoEx" },
    { 0x5786CC6E, "NvAPI_GPU_CudaEnumComputeCapableGpus" },
    { 0x0078DBA2, "NvAPI_GPU_GetConnectedDisplayIds" },
    { 0xAE457190, "NvAPI_DISP_GetDisplayIdByDisplayName" },
    { 0x01E87354, "NvAPI_D3D12_GetGraphicsCapabilities" },
    { 0x3DFACEC8, "NvAPI_D3D12_IsNvShaderExtnOpCodeSupported" },
    { 0x85A6C2A0, "NvAPI_D3D12_GetRaytracingCaps" },
    { 0xAC1CA9E0, "NvAPI_D3D_SetSleepMode" },
    { 0xAEF96CA1, "NvAPI_D3D_GetSleepStatus" },
    { 0x0694D52E, "NvAPI_DRS_CreateSession" },
    { 0x375DBD6B, "NvAPI_DRS_LoadSettings" },
};
#define WATCH_COUNT (sizeof(g_watch) / sizeof(g_watch[0]))

static void logf(const char *fmt, ...)
{
    wchar_t path[MAX_PATH];
    FILE *f = NULL;
    SYSTEMTIME st;
    va_list ap;

    if (!g_trace) return;
    if (!GetTempPathW(MAX_PATH, path)) return;
    wcscat_s(path, MAX_PATH, L"nvapi_proxy.log");
    if (_wfopen_s(&f, path, L"a") != 0 || !f) return;
    GetLocalTime(&st);
    fprintf(f, "[%02d:%02d:%02d.%03d pid=%lu] ", st.wHour, st.wMinute, st.wSecond,
            st.wMilliseconds, GetCurrentProcessId());
    va_start(ap, fmt); vfprintf(f, fmt, ap); va_end(ap);
    fputc('\n', f);
    fclose(f);
}

static int read_trace_level(void)
{
    DWORD value = 0, size = sizeof(value);

    if (RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\GpuVM\\NvapiProxy", L"Trace",
                     RRF_RT_REG_DWORD, NULL, &value, &size) == ERROR_SUCCESS)
        return (int)value;
    return 0;
}

static const char *module_of(void *addr, char *buf, DWORD size)
{
    HMODULE mod = NULL;
    char path[MAX_PATH], *name;

    buf[0] = 0;
    if (!GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, (LPCSTR)addr, &mod) ||
        !GetModuleFileNameA(mod, path, MAX_PATH))
        return "?";
    name = strrchr(path, '\\');
    strncpy_s(buf, size, name ? name + 1 : path, _TRUNCATE);
    return buf;
}

static bool load_orig(void)
{
    if (g_qi) return true;
    EnterCriticalSection(&g_cs);
    if (!g_qi) {
        wchar_t path[MAX_PATH];
        char exe[MAX_PATH];
        GetSystemDirectoryW(path, MAX_PATH);
        wcscat_s(path, MAX_PATH, L"\\nvapi64_orig.dll");
        g_orig = LoadLibraryW(path);
        if (g_orig) g_qi = (QI_t)GetProcAddress(g_orig, "nvapi_QueryInterface");
        g_trace = read_trace_level();
        if (!GetModuleFileNameA(NULL, exe, MAX_PATH)) exe[0] = 0;
        logf("init: exe=%s nvapi64_orig.dll=%p nvapi_QueryInterface=%p trace=%d",
             exe, g_orig, g_qi, g_trace);
    }
    LeaveCriticalSection(&g_cs);
    return g_qi != NULL;
}

static void note_watch(Watch *w, NvAPI_Status r, void *ret)
{
    char mod[64];
    LONG n = InterlockedIncrement(&w->calls);
    LONG f = r != NVAPI_OK ? InterlockedIncrement(&w->fails) : 0;

    if (g_trace >= 2 && (n <= 4 || (f && f <= 16)))
        logf("%s = %d (call %ld, from %s)", w->name, r, n, module_of(ret, mod, sizeof(mod)));
}

static bool luid_from_device(IUnknown *dev, LUID *out);

/* Calls whose first argument is the game's D3D device: they tell which
   adapter the device lives on before NGX asks for the GPU's LUID. */
static bool takes_device(NvU32 id)
{
    return id == 0x01E87354 || id == 0x3DFACEC8 || id == 0x85A6C2A0 ||
           id == 0xAC1CA9E0 || id == 0xAEF96CA1;
}

/* Reflex calls these every frame; resolving the device walks every DXGI
   adapter, which in a GPU-P guest is a round trip to the host per adapter.
   Resolve each device once. */
static void *g_lastDevice;

static void capture_device(void *dev)
{
    LUID l;
    bool ok, same, changed = false;

    if (!dev) return;
    EnterCriticalSection(&g_cs);
    same = dev == g_lastDevice;
    LeaveCriticalSection(&g_cs);
    if (same) return;
    ok = luid_from_device((IUnknown *)dev, &l);
    EnterCriticalSection(&g_cs);
    g_lastDevice = dev;
    if (ok) {
        changed = !g_haveDeviceLuid || g_deviceLuid.LowPart != l.LowPart || g_deviceLuid.HighPart != l.HighPart;
        g_deviceLuid = l; g_haveDeviceLuid = true;
    }
    LeaveCriticalSection(&g_cs);
    if (changed) logf("device seen: luid=%08X%08X", l.HighPart, l.LowPart);
}

static NvAPI_Status watch_call(int i, void *ret, void *a, void *b, void *c, void *d, void *e, void *f)
{
    if (takes_device(g_watch[i].id)) capture_device(a);
    NvAPI_Status r = ((Fwd6_t)g_watch[i].real)(a, b, c, d, e, f);
    note_watch(&g_watch[i], r, ret);
    return r;
}

#define WATCH_THUNK(i) \
    static NvAPI_Status __cdecl watch##i(void *a, void *b, void *c, void *d, void *e, void *f) \
    { return watch_call(i, _ReturnAddress(), a, b, c, d, e, f); }
WATCH_THUNK(0)  WATCH_THUNK(1)  WATCH_THUNK(2)  WATCH_THUNK(3)  WATCH_THUNK(4)  WATCH_THUNK(5)
WATCH_THUNK(6)  WATCH_THUNK(7)  WATCH_THUNK(8)  WATCH_THUNK(9)  WATCH_THUNK(10) WATCH_THUNK(11)
WATCH_THUNK(12) WATCH_THUNK(13) WATCH_THUNK(14) WATCH_THUNK(15) WATCH_THUNK(16) WATCH_THUNK(17)
static void *const g_watchThunks[] = {
    (void *)watch0,  (void *)watch1,  (void *)watch2,  (void *)watch3,  (void *)watch4,  (void *)watch5,
    (void *)watch6,  (void *)watch7,  (void *)watch8,  (void *)watch9,  (void *)watch10, (void *)watch11,
    (void *)watch12, (void *)watch13, (void *)watch14, (void *)watch15, (void *)watch16, (void *)watch17,
};
static_assert(sizeof(g_watchThunks) / sizeof(g_watchThunks[0]) == WATCH_COUNT, "one thunk per watched call");

/* Walk DXGI's hardware NVIDIA adapters. With `want` NULL the first one is
   returned in `out` (fallback when no device has been seen yet: a caller
   asking for the mapping before creating a device); otherwise TRUE only if
   `want` is one of them. */
static bool nvidia_adapter(const LUID *want, DXGI_ADAPTER_DESC1 *desc, LARGE_INTEGER *umd)
{
    typedef HRESULT (WINAPI *CreateFactory1_t)(REFIID, void **);
    HMODULE dxgi = LoadLibraryW(L"dxgi.dll");
    CreateFactory1_t create;
    IDXGIFactory1 *factory = NULL;
    bool found = false;
    UINT nvidia = 0;

    if (!dxgi) return false;
    create = (CreateFactory1_t)GetProcAddress(dxgi, "CreateDXGIFactory1");
    if (!create || FAILED(create(__uuidof(IDXGIFactory1), (void **)&factory)) || !factory)
        return false;
    /* Without a device, follow the order games use (high performance first):
       in a GPU-P guest that puts a display adapter linked to the GPU first,
       and that is where the game's device lands. */
    IDXGIFactory6 *f6 = NULL;
    if (!want) factory->QueryInterface(__uuidof(IDXGIFactory6), (void **)&f6);
    for (UINT i = 0;; i++) {
        IDXGIAdapter1 *ad = NULL;
        DXGI_ADAPTER_DESC1 d;
        if (f6) {
            if (f6->EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                               __uuidof(IDXGIAdapter1), (void **)&ad) != S_OK || !ad) break;
        } else if (factory->EnumAdapters1(i, &ad) != S_OK || !ad) break;
        ad->GetDesc1(&d);
        if (d.VendorId == 0x10DE && !(d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) {
            nvidia++;
            if (!found && (!want || (want->LowPart == d.AdapterLuid.LowPart &&
                                     want->HighPart == d.AdapterLuid.HighPart))) {
                if (desc) *desc = d;
                if (umd && FAILED(ad->CheckInterfaceSupport(__uuidof(IDXGIDevice), umd)))
                    umd->QuadPart = 0;
                found = true;
            }
        }
        ad->Release();
    }
    if (f6) f6->Release();
    factory->Release();
    if (!want && nvidia > 1)
        logf("warning: %u NVIDIA adapters and no device seen yet; using the first in high-performance order", nvidia);
    return found;
}

static bool nvidia_adapter_luid(const LUID *want, LUID *out)
{
    DXGI_ADAPTER_DESC1 d;
    if (!nvidia_adapter(want, &d, NULL)) return false;
    if (out) *out = d.AdapterLuid;
    return true;
}

/* LUID of the adapter behind a D3D11 or D3D12 device, if it is an NVIDIA one
   (a guest can also carry another vendor's paravirtualized GPU; a device on
   that one must not become "the NVIDIA adapter"). */
static bool luid_from_device(IUnknown *dev, LUID *out)
{
    IDXGIDevice *dxgiDev = NULL;
    ID3D12Device *d12 = NULL;
    LUID l = {};
    bool ok = false;

    if (!dev) return false;
    if (SUCCEEDED(dev->QueryInterface(__uuidof(IDXGIDevice), (void **)&dxgiDev)) && dxgiDev) {
        IDXGIAdapter *ad = NULL;
        if (SUCCEEDED(dxgiDev->GetAdapter(&ad)) && ad) {
            DXGI_ADAPTER_DESC d;
            ad->GetDesc(&d);
            l = d.AdapterLuid;
            ad->Release();
            ok = true;
        }
        dxgiDev->Release();
    } else if (SUCCEEDED(dev->QueryInterface(__uuidof(ID3D12Device), (void **)&d12)) && d12) {
        l = d12->GetAdapterLuid();
        d12->Release();
        ok = true;
    }
    if (!ok || !nvidia_adapter_luid(&l, NULL)) return false;
    *out = l;
    return true;
}

static bool current_luid(LUID *out)
{
    bool have;
    EnterCriticalSection(&g_cs);
    have = g_haveDeviceLuid;
    if (have) *out = g_deviceLuid;
    LeaveCriticalSection(&g_cs);
    return have || nvidia_adapter_luid(NULL, out);
}

static NvAPI_Status __cdecl my_IsFatbin(IsFatbin_t real, const char *tag, IUnknown *dev, bool *sup)
{
    LUID l = {};
    NvAPI_Status r;

    if (luid_from_device(dev, &l)) {
        EnterCriticalSection(&g_cs);
        g_deviceLuid = l; g_haveDeviceLuid = true;
        LeaveCriticalSection(&g_cs);
    }
    r = real ? real(dev, sup) : NVAPI_NOT_SUPPORTED;
    if (g_trace || r != NVAPI_OK || (sup && !*sup))
        logf("%s(dev=%p) = %d supported=%d luid=%08X%08X", tag, dev, r,
             (sup && r == NVAPI_OK) ? (int)*sup : -1, l.HighPart, l.LowPart);
    return r;
}
static NvAPI_Status __cdecl my_IsFatbin11(IUnknown *dev, bool *sup)
{ return my_IsFatbin(g_realIsFatbin11, "NvAPI_D3D11_IsFatbinPTXSupported", dev, sup); }
static NvAPI_Status __cdecl my_IsFatbin12(IUnknown *dev, bool *sup)
{ return my_IsFatbin(g_realIsFatbin12, "NvAPI_D3D12_IsFatbinPTXSupported", dev, sup); }

static NvAPI_Status __cdecl my_GetAdapterIdFromPhysicalGpu(NvHandle hPhys, LUID *pLuid)
{
    NvAPI_Status r = g_realGetAdapterId ? g_realGetAdapterId(hPhys, pLuid) : NVAPI_NOT_SUPPORTED;
    char mod[64];
    LUID l;

    if (r == NVAPI_OK || !pLuid) return r;
    if (!current_luid(&l)) {
        logf("GetAdapterIdFromPhysicalGpu: real=%d and no adapter LUID available", r);
        return r;
    }
    *pLuid = l;
    logf("GetAdapterIdFromPhysicalGpu(gpu=%p): real=%d -> emulated luid=%08X%08X (%s, from %s)",
         hPhys, r, l.HighPart, l.LowPart, g_haveDeviceLuid ? "device" : "dxgi",
         module_of(_ReturnAddress(), mod, sizeof(mod)));
    return NVAPI_OK;
}

static bool first_physical_gpu(NvHandle *out)
{
    EnumGPUs_t enumPhys = (EnumGPUs_t)g_qi(ID_EnumPhysicalGPUs);
    NvHandle hs[NVAPI_MAX_PHYSICAL_GPUS] = {};
    NvU32 n = 0;
    NvAPI_Status r = enumPhys ? enumPhys(hs, &n) : NVAPI_NOT_SUPPORTED;

    if (r != NVAPI_OK || n == 0) {
        logf("EnumPhysicalGPUs=%d count=%u: nothing to emulate with", r, n);
        return false;
    }
    *out = hs[0];
    return true;
}

static NvAPI_Status __cdecl my_GetLogicalGpuInfo(NvHandle hLogical, NV_LOGICAL_GPU_DATA_V1 *p)
{
    NvAPI_Status r = NVAPI_NOT_SUPPORTED;
    NvHandle phys;
    NvU32 structSize;
    char mod[64];
    LUID l;

    if (g_realGetLogicalGpuInfo && hLogical != SYNTHETIC_LOGICAL)
        r = g_realGetLogicalGpuInfo(hLogical, p);
    if (r == NVAPI_OK || !p) return r;
    structSize = p->version & 0xFFFF;
    if (structSize < sizeof(NV_LOGICAL_GPU_DATA_V1)) {
        logf("GetLogicalGpuInfo: real=%d, struct v%u size %u too small, not emulated",
             r, p->version >> 16, structSize);
        return r;
    }
    if (!first_physical_gpu(&phys)) return r;
    if (!current_luid(&l)) {
        logf("GetLogicalGpuInfo: real=%d and no adapter LUID available", r);
        return r;
    }
    p->physicalGpuCount = 1;
    p->physicalGpuHandles[0] = phys;
    if (p->pOSAdapterId) *(LUID *)p->pOSAdapterId = l;
    logf("GetLogicalGpuInfo(logical=%p): real=%d -> emulated gpu=%p luid=%08X%08X (%s, from %s)",
         hLogical, r, phys, l.HighPart, l.LowPart, g_haveDeviceLuid ? "device" : "dxgi",
         module_of(_ReturnAddress(), mod, sizeof(mod)));
    return NVAPI_OK;
}

static NvAPI_Status __cdecl my_GetLogicalGPUFromPhysicalGPU(NvHandle hPhys, NvHandle *pLogical)
{
    NvAPI_Status r = g_realLogicalFromPhysical ? g_realLogicalFromPhysical(hPhys, pLogical) : NVAPI_NOT_SUPPORTED;
    EnumGPUs_t enumLogical;
    NvHandle hs[NVAPI_MAX_LOGICAL_GPUS] = {};
    NvU32 n = 0;
    char mod[64];

    if (r == NVAPI_OK || !pLogical) {
        if (g_trace >= 2) logf("GetLogicalGPUFromPhysicalGPU(gpu=%p) = %d", hPhys, r);
        return r;
    }
    enumLogical = (EnumGPUs_t)g_qi(ID_EnumLogicalGPUs);
    if (enumLogical && enumLogical(hs, &n) == NVAPI_OK && n > 0)
        *pLogical = hs[0];
    else
        *pLogical = SYNTHETIC_LOGICAL;
    logf("GetLogicalGPUFromPhysicalGPU(gpu=%p): real=%d -> emulated logical=%p (%s, from %s)",
         hPhys, r, *pLogical, *pLogical == SYNTHETIC_LOGICAL ? "synthetic" : "EnumLogicalGPUs",
         module_of(_ReturnAddress(), mod, sizeof(mod)));
    return NVAPI_OK;
}

static NvAPI_Status __cdecl my_GetPhysicalGPUsFromLogicalGPU(NvHandle hLogical, NvHandle *phys, NvU32 *count)
{
    NvAPI_Status r = NVAPI_NOT_SUPPORTED;
    NvHandle first;

    if (g_realPhysicalFromLogical && hLogical != SYNTHETIC_LOGICAL)
        r = g_realPhysicalFromLogical(hLogical, phys, count);
    if (r == NVAPI_OK || !phys || !count || !first_physical_gpu(&first)) return r;
    phys[0] = first;
    *count = 1;
    logf("GetPhysicalGPUsFromLogicalGPU(logical=%p): real=%d -> emulated gpu=%p", hLogical, r, first);
    return NVAPI_OK;
}

static bool arch_from_device_id(UINT id, NvU32 *arch, NvU32 *impl)
{
    static const struct { UINT lo, hi; NvU32 arch, impl; } table[] = {
        { 0x1E00, 0x1E7F, 0x160, 0x02 }, { 0x1E80, 0x1EFF, 0x160, 0x04 },
        { 0x1F00, 0x1F7F, 0x160, 0x06 }, { 0x1F80, 0x1FFF, 0x160, 0x07 },
        { 0x2180, 0x21FF, 0x160, 0x08 },
        { 0x2200, 0x223F, 0x170, 0x02 }, { 0x2400, 0x247F, 0x170, 0x03 },
        { 0x2480, 0x24FF, 0x170, 0x04 }, { 0x2500, 0x257F, 0x170, 0x06 },
        { 0x2580, 0x25FF, 0x170, 0x07 },
        { 0x2680, 0x26FF, 0x190, 0x02 }, { 0x2700, 0x277F, 0x190, 0x03 },
        { 0x2780, 0x27FF, 0x190, 0x04 }, { 0x2800, 0x287F, 0x190, 0x06 },
        { 0x2880, 0x28FF, 0x190, 0x07 },
    };
    for (size_t i = 0; i < sizeof(table) / sizeof(table[0]); i++)
        if (id >= table[i].lo && id <= table[i].hi) {
            *arch = table[i].arch;
            *impl = table[i].impl;
            return true;
        }
    return false;
}

static NvAPI_Status __cdecl my_GetArchInfo(NvHandle hPhys, NV_GPU_ARCH_INFO_V2 *p)
{
    NvAPI_Status r = g_realGetArchInfo ? g_realGetArchInfo(hPhys, p) : NVAPI_NOT_SUPPORTED;
    DXGI_ADAPTER_DESC1 d;
    NvU32 arch, impl;
    LUID l;

    if (r == NVAPI_OK || !p) {
        if (g_trace >= 2 && p)
            logf("GPU_GetArchInfo(gpu=%p) = %d arch=0x%X impl=0x%X rev=0x%X", hPhys, r,
                 r == NVAPI_OK ? p->architecture : 0, r == NVAPI_OK ? p->implementation : 0,
                 r == NVAPI_OK ? p->revision : 0);
        return r;
    }
    if (p->version != (sizeof(NV_GPU_ARCH_INFO_V2) | (2u << 16)) || !current_luid(&l) ||
        !nvidia_adapter(&l, &d, NULL) || !arch_from_device_id(d.DeviceId, &arch, &impl)) {
        logf("GPU_GetArchInfo(gpu=%p): real=%d, not emulated (version=0x%X)", hPhys, r, p->version);
        return r;
    }
    p->architecture = arch;
    p->implementation = impl;
    p->revision = 0x11;
    logf("GPU_GetArchInfo(gpu=%p): real=%d -> emulated arch=0x%X impl=0x%X from device 0x%04X",
         hPhys, r, arch, impl, d.DeviceId);
    return NVAPI_OK;
}

static NvAPI_Status __cdecl my_GetDriverAndBranchVersion(NvU32 *version, char *branch)
{
    NvAPI_Status r = g_realDriverAndBranch ? g_realDriverAndBranch(version, branch) : NVAPI_NOT_SUPPORTED;
    LARGE_INTEGER umd = {};
    LUID l;
    NvU32 v;

    if (r == NVAPI_OK || !version) {
        if (g_trace >= 2 && version)
            logf("SYS_GetDriverAndBranchVersion = %d version=%u branch=%s", r,
                 r == NVAPI_OK ? *version : 0, (r == NVAPI_OK && branch) ? branch : "");
        return r;
    }
    if (!current_luid(&l) || !nvidia_adapter(&l, NULL, &umd) || !umd.QuadPart) {
        logf("SYS_GetDriverAndBranchVersion: real=%d, not emulated", r);
        return r;
    }
    /* 32.0.16.1088 -> 61088 (610.88): last digit of the third field, then the fourth. */
    v = (HIWORD(umd.LowPart) % 10) * 10000 + LOWORD(umd.LowPart);
    *version = v;
    if (branch) sprintf_s(branch, NVAPI_SHORT_STRING_MAX, "r%u_00", v / 100);
    logf("SYS_GetDriverAndBranchVersion: real=%d -> emulated %u.%02u", r, v / 100, v % 100);
    return NVAPI_OK;
}

extern "C" __declspec(dllexport) void *__cdecl nvapi_QueryInterface(NvU32 id)
{
    void *real;
    char mod[64];

    if (!load_orig()) return NULL;
    real = g_qi(id);
    if (g_trace) logf("QueryInterface(0x%08X) -> %p from %s", id, real,
                      module_of(_ReturnAddress(), mod, sizeof(mod)));
    switch (id) {
    case ID_GetLogicalGpuInfo:
        g_realGetLogicalGpuInfo = (GetLogicalGpuInfo_t)real;
        return (void *)my_GetLogicalGpuInfo;
    case ID_GetAdapterIdFromPhysicalGpu:
        g_realGetAdapterId = (GetAdapterId_t)real;
        return (void *)my_GetAdapterIdFromPhysicalGpu;
    case ID_D3D11_IsFatbinPTXSupported:
        g_realIsFatbin11 = (IsFatbin_t)real;
        return (void *)my_IsFatbin11;
    case ID_D3D12_IsFatbinPTXSupported:
        g_realIsFatbin12 = (IsFatbin_t)real;
        return (void *)my_IsFatbin12;
    case ID_GetLogicalGPUFromPhysicalGPU:
        g_realLogicalFromPhysical = (LogicalFromPhysical_t)real;
        return (void *)my_GetLogicalGPUFromPhysicalGPU;
    case ID_GetPhysicalGPUsFromLogicalGPU:
        g_realPhysicalFromLogical = (PhysicalFromLogical_t)real;
        return (void *)my_GetPhysicalGPUsFromLogicalGPU;
    case ID_GPU_GetArchInfo:
        g_realGetArchInfo = (GetArchInfo_t)real;
        return (void *)my_GetArchInfo;
    case ID_SYS_GetDriverAndBranchVersion:
        g_realDriverAndBranch = (DriverAndBranch_t)real;
        return (void *)my_GetDriverAndBranchVersion;
    }
    if (real && (g_trace >= 2 || takes_device(id)))
        for (int i = 0; i < (int)WATCH_COUNT; i++)
            if (g_watch[i].id == id) {
                g_watch[i].real = real;
                return g_watchThunks[i];
            }
    return real;
}

/* Marks the DLL as GpuVM's proxy, so it is never taken for NVIDIA's stub. */
extern "C" __declspec(dllexport) unsigned int __cdecl gpuvm_nvapi_proxy(void)
{
    return 0x47505601;  /* "GPV" + interface version 1 */
}

BOOL WINAPI DllMain(HINSTANCE h, DWORD reason, LPVOID)
{
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(h);
        InitializeCriticalSection(&g_cs);
    }
    return TRUE;
}
