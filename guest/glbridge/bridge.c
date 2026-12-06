// GpuVM OpenGL/Vulkan bridge for GPU-P guests.
// Takes the place of NVIDIA's ICD (nvoglv64.dll / nvoglv32.dll) in the guest's HostDriverStore copy and loads the
// real one, renamed next to it. Before the real DllMain runs, it patches only the real module's own imports so that
// its GPU discovery sees the virtual display as an NVIDIA display owned by the paravirtual NVIDIA adapter.
// The game process keeps seeing the real displays and adapters.
// Nothing is logged unless an administrator sets the DWORD HKLM\SOFTWARE\GpuVM\GlBridge\Trace: then the account
// running the program gets %TEMP%\gpuvm-gl-bridge.log. No shared folder is ever written.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <dwmapi.h>
#include <winternl.h>
#include <stdio.h>
#include <string.h>
#include "vk_min.h"

#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "dwmapi.lib")

#ifdef _WIN64
#define REAL_NAME L"nvoglv64_nv.dll"
#else
#define REAL_NAME L"nvoglv32_nv.dll"
#endif

#define EXPORT_COUNT 33
static const char *const g_names[EXPORT_COUNT] = {
    "DrvCopyContext", "DrvCreateContext", "DrvCreateLayerContext", "DrvDeleteContext", "DrvDescribeLayerPlane",
    "DrvDescribePixelFormat", "DrvGetLayerPaletteEntries", "DrvGetProcAddress", "DrvPresentBuffers",
    "DrvRealizeLayerPalette", "DrvReleaseContext", "DrvSetCallbackProcs", "DrvSetContext", "DrvSetLayerPaletteEntries",
    "DrvSetPixelFormat", "DrvShareLists", "DrvSwapBuffers", "DrvSwapLayerBuffers", "DrvValidateVersion",
    "vkCreateInstance", "vkEnumerateInstanceExtensionProperties", "vkEnumerateInstanceLayerProperties",
    "vkEnumerateInstanceVersion", "vkGetInstanceProcAddr", "vkGetProcAddressNV", "vk_gr2608GetDeviceProcAddr",
    "vk_gr2608GetInstanceProcAddr", "vk_icdEnumerateAdapterPhysicalDevices", "vk_icdGetInstanceProcAddr",
    "vk_icdGetPhysicalDeviceProcAddr", "vk_icdNegotiateLoaderICDInterfaceVersion", "vk_optimusGetDeviceProcAddr",
    "vk_optimusGetInstanceProcAddr",
};
void *g_fn[EXPORT_COUNT];

typedef UINT D3DKMT_HANDLE;
typedef struct { D3DKMT_HANDLE hAdapter; LUID AdapterLuid; ULONG NumOfSources; BOOL bPrecisePresentRegionsPreferred; } KMT_ADAPTERINFO;
typedef struct { ULONG NumAdapters; KMT_ADAPTERINFO *pAdapters; } KMT_ENUMADAPTERS2;
typedef struct { D3DKMT_HANDLE hAdapter; UINT Type; void *pPrivateDriverData; UINT PrivateDriverDataSize; } KMT_QUERYADAPTERINFO;
typedef struct { UINT PhysicalAdapterIndex; UINT VendorID, DeviceID, SubVendorID, SubSystemID, RevisionID, BusType; } KMT_QUERY_DEVICE_IDS;
typedef struct { HDC hDc; D3DKMT_HANDLE hAdapter; LUID AdapterLuid; UINT VidPnSourceId; } KMT_OPENADAPTERFROMHDC;
typedef struct { LUID AdapterLuid; D3DKMT_HANDLE hAdapter; } KMT_OPENADAPTERFROMLUID;
typedef struct { WCHAR DeviceName[32]; D3DKMT_HANDLE hAdapter; LUID AdapterLuid; UINT VidPnSourceId; } KMT_OPENADAPTERFROMGDIDISPLAYNAME;
typedef struct { D3DKMT_HANDLE hAdapter; } KMT_CLOSEADAPTER;
typedef struct { D3DKMT_HANDLE hAdapter; D3DKMT_HANDLE hDevice; UINT VidPnSourceId; } KMT_WAITFORVBLANK;
#define KMTQAITYPE_ADAPTERTYPE 15
#define KMTQAITYPE_PHYSICALADAPTERDEVICEIDS 31
#define ADAPTERTYPE_PARAVIRTUALIZED 0x80

typedef LONG (APIENTRY *PFN_ENUM2)(KMT_ENUMADAPTERS2 *);
typedef LONG (APIENTRY *PFN_QUERY)(KMT_QUERYADAPTERINFO *);
typedef LONG (APIENTRY *PFN_FROMHDC)(KMT_OPENADAPTERFROMHDC *);
typedef LONG (APIENTRY *PFN_FROMGDINAME)(KMT_OPENADAPTERFROMGDIDISPLAYNAME *);
typedef LONG (APIENTRY *PFN_FROMLUID)(KMT_OPENADAPTERFROMLUID *);
typedef LONG (APIENTRY *PFN_CLOSE)(KMT_CLOSEADAPTER *);
typedef LONG (APIENTRY *PFN_WAITVBLANK)(KMT_WAITFORVBLANK *);
static PFN_ENUM2 pEnum2;
static PFN_QUERY pQuery;
static PFN_FROMHDC pFromHdc;
static PFN_FROMLUID pFromLuid;
static PFN_FROMGDINAME pFromGdiName;
static PFN_CLOSE pClose;
static PFN_WAITVBLANK pWaitVblank;

typedef struct { ULONG Flags; const UNICODE_STRING *FullDllName; const UNICODE_STRING *BaseDllName; void *DllBase; ULONG SizeOfImage; } LDR_NOTIFY_DATA;
typedef VOID (CALLBACK *PFN_LDR_NOTIFY)(ULONG, const LDR_NOTIFY_DATA *, void *);
typedef LONG (NTAPI *PFN_LDR_REGISTER)(ULONG, PFN_LDR_NOTIFY, void *, void **);
typedef LONG (NTAPI *PFN_LDR_UNREGISTER)(void *);
typedef BOOL (WINAPI *PFN_DLLMAIN)(HINSTANCE, DWORD, void *);

static HMODULE g_self;
static HMODULE g_real;
static INIT_ONCE g_once = INIT_ONCE_STATIC_INIT;
static BOOL g_havePv;
static LUID g_pvLuid;
static UINT g_pvDevice;
static PFN_DLLMAIN g_realEntry;
static LONG g_entrySwapped, g_iatPatched, g_displaysRewritten, g_adaptersSwapped;

static DWORD g_trace;

static void read_trace(void)
{
    DWORD size = sizeof g_trace;
    if (RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\GpuVM\\GlBridge", L"Trace", RRF_RT_REG_DWORD, NULL, &g_trace, &size) != ERROR_SUCCESS)
        g_trace = 0;
}

static void trace(const char *fmt, ...)
{
    if (!g_trace)
        return;
    char buf[512];
    wchar_t path[MAX_PATH];
    va_list ap;
    int n = _snprintf_s(buf, sizeof buf, _TRUNCATE, "[%lu] ", GetCurrentProcessId());
    va_start(ap, fmt);
    _vsnprintf_s(buf + n, sizeof buf - n, _TRUNCATE, fmt, ap);
    va_end(ap);
    OutputDebugStringA(buf);
    DWORD len = GetTempPathW(MAX_PATH, path);
    if (!len || len >= MAX_PATH || wcscat_s(path, MAX_PATH, L"gpuvm-gl-bridge.log") != 0)
        return;
    HANDLE f = CreateFileW(path, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (f != INVALID_HANDLE_VALUE) {
        DWORD w;
        WriteFile(f, buf, (DWORD)strlen(buf), &w, NULL);
        WriteFile(f, "\r\n", 2, &w, NULL);
        CloseHandle(f);
    }
}

static void find_pv_adapter(void)
{
    KMT_ENUMADAPTERS2 e = {0};
    if (!pEnum2 || pEnum2(&e) != 0 || e.NumAdapters == 0)
        return;
    e.pAdapters = (KMT_ADAPTERINFO *)HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, e.NumAdapters * sizeof(KMT_ADAPTERINFO));
    if (!e.pAdapters || pEnum2(&e) != 0)
        return;
    for (ULONG i = 0; i < e.NumAdapters; i++) {
        UINT type = 0;
        KMT_QUERY_DEVICE_IDS ids = {0};
        KMT_QUERYADAPTERINFO q = {e.pAdapters[i].hAdapter, KMTQAITYPE_ADAPTERTYPE, &type, sizeof type};
        pQuery(&q);
        KMT_QUERYADAPTERINFO q2 = {e.pAdapters[i].hAdapter, KMTQAITYPE_PHYSICALADAPTERDEVICEIDS, &ids, sizeof ids};
        pQuery(&q2);
        trace("adapter %lu luid %08lx:%08lx sources %lu type 0x%x vendor 0x%04x device 0x%04x", i,
             e.pAdapters[i].AdapterLuid.HighPart, e.pAdapters[i].AdapterLuid.LowPart, e.pAdapters[i].NumOfSources, type,
             ids.VendorID, ids.DeviceID);
        if (!g_havePv && (type & ADAPTERTYPE_PARAVIRTUALIZED) && ids.VendorID == 0x10de) {
            g_havePv = TRUE;
            g_pvLuid = e.pAdapters[i].AdapterLuid;
            g_pvDevice = ids.DeviceID;
        }
        KMT_CLOSEADAPTER c = {e.pAdapters[i].hAdapter};
        pClose(&c);
    }
    HeapFree(GetProcessHeap(), 0, e.pAdapters);
}

static BOOL WINAPI hook_EnumDisplayDevicesA(LPCSTR dev, DWORD i, PDISPLAY_DEVICEA dd, DWORD flags)
{
    BOOL r = EnumDisplayDevicesA(dev, i, dd, flags);
    if (r && dev == NULL && g_havePv && (dd->StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) &&
        !(dd->StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER) && !strstr(dd->DeviceID, "VEN_10DE")) {
        trace("display %s '%s' %s -> NVIDIA", dd->DeviceName, dd->DeviceString, dd->DeviceID);
        _snprintf_s(dd->DeviceID, sizeof dd->DeviceID, _TRUNCATE, "PCI\\VEN_10DE&DEV_%04X&SUBSYS_00000000&REV_A1", g_pvDevice);
        InterlockedIncrement(&g_displaysRewritten);
    }
    return r;
}

// The paravirtual adapter has no display of its own, so the vertical blank is waited on the display the program
// opened: each swapped handle keeps that display's adapter and source until the driver closes it.
#define SWAP_SLOTS 32
typedef struct { D3DKMT_HANDLE pv, display; UINT source; } SWAPPED;
static SWAPPED g_swapped[SWAP_SLOTS];
static SRWLOCK g_swapLock = SRWLOCK_INIT;

static void remember_swap(D3DKMT_HANDLE pv, D3DKMT_HANDLE display, UINT source)
{
    AcquireSRWLockExclusive(&g_swapLock);
    for (int i = 0; i < SWAP_SLOTS; i++)
        if (!g_swapped[i].pv) {
            g_swapped[i].pv = pv;
            g_swapped[i].display = display;
            g_swapped[i].source = source;
            display = 0;
            break;
        }
    ReleaseSRWLockExclusive(&g_swapLock);
    if (display) {
        KMT_CLOSEADAPTER c = {display};
        pClose(&c);
    }
}

static BOOL display_of(D3DKMT_HANDLE pv, D3DKMT_HANDLE *display, UINT *source)
{
    BOOL found = FALSE;
    AcquireSRWLockShared(&g_swapLock);
    for (int i = 0; i < SWAP_SLOTS && !found; i++)
        if (g_swapped[i].pv == pv) {
            *display = g_swapped[i].display;
            *source = g_swapped[i].source;
            found = TRUE;
        }
    ReleaseSRWLockShared(&g_swapLock);
    return found;
}

static D3DKMT_HANDLE forget_swap(D3DKMT_HANDLE pv)
{
    D3DKMT_HANDLE display = 0;
    AcquireSRWLockExclusive(&g_swapLock);
    for (int i = 0; i < SWAP_SLOTS; i++)
        if (g_swapped[i].pv == pv) {
            display = g_swapped[i].display;
            g_swapped[i].pv = 0;
            break;
        }
    ReleaseSRWLockExclusive(&g_swapLock);
    return display;
}

static BOOL swap_to_pv(D3DKMT_HANDLE *h, LUID *luid, UINT *source, const char *what)
{
    if (!g_havePv || (luid->LowPart == g_pvLuid.LowPart && luid->HighPart == g_pvLuid.HighPart))
        return FALSE;
    KMT_OPENADAPTERFROMLUID o = {g_pvLuid, 0};
    LONG s = pFromLuid(&o);
    if (s == 0) {
        remember_swap(o.hAdapter, *h, *source);
        *h = o.hAdapter;
        *luid = g_pvLuid;
        *source = 0;
        InterlockedIncrement(&g_adaptersSwapped);
    }
    trace("%s -> paravirtual adapter (status 0x%lx)", what, s);
    return s == 0;
}

static LONG APIENTRY hook_OpenAdapterFromHdc(KMT_OPENADAPTERFROMHDC *p)
{
    LONG s = pFromHdc(p);
    if (s == 0)
        swap_to_pv(&p->hAdapter, &p->AdapterLuid, &p->VidPnSourceId, "OpenAdapterFromHdc");
    return s;
}

static LONG APIENTRY hook_OpenAdapterFromGdiDisplayName(KMT_OPENADAPTERFROMGDIDISPLAYNAME *p)
{
    LONG s = pFromGdiName(p);
    if (s == 0)
        swap_to_pv(&p->hAdapter, &p->AdapterLuid, &p->VidPnSourceId, "OpenAdapterFromGdiDisplayName");
    return s;
}

static LONG APIENTRY hook_WaitForVerticalBlankEvent(KMT_WAITFORVBLANK *p)
{
    KMT_WAITFORVBLANK w = {0};
    if (p && display_of(p->hAdapter, &w.hAdapter, &w.VidPnSourceId)) {
        LONG s = pWaitVblank(&w);
        if (s == 0)
            return 0;
        trace("vertical blank on the display -> 0x%lx, waiting for the compositor", s);
        if (SUCCEEDED(DwmFlush()))
            return 0;
    }
    return pWaitVblank(p);
}

static LONG APIENTRY hook_CloseAdapter(KMT_CLOSEADAPTER *p)
{
    LONG s = pClose(p);
    if (s == 0) {
        KMT_CLOSEADAPTER c = {forget_swap(p->hAdapter)};
        if (c.hAdapter)
            pClose(&c);
    }
    return s;
}

#define KMT_SLOTS 160
static void *g_kmt[KMT_SLOTS];
static const char *g_kmtn[KMT_SLOTS];
static LONG g_kmtCount;
#define KW(i) static LONG APIENTRY kw##i(void *p) { LONG s = ((LONG (APIENTRY *)(void *))g_kmt[i])(p); if (s < 0) trace("%s -> 0x%lx", g_kmtn[i], s); return s; }
KW(0)
KW(1)
KW(2)
KW(3)
KW(4)
KW(5)
KW(6)
KW(7)
KW(8)
KW(9)
KW(10)
KW(11)
KW(12)
KW(13)
KW(14)
KW(15)
KW(16)
KW(17)
KW(18)
KW(19)
KW(20)
KW(21)
KW(22)
KW(23)
KW(24)
KW(25)
KW(26)
KW(27)
KW(28)
KW(29)
KW(30)
KW(31)
KW(32)
KW(33)
KW(34)
KW(35)
KW(36)
KW(37)
KW(38)
KW(39)
KW(40)
KW(41)
KW(42)
KW(43)
KW(44)
KW(45)
KW(46)
KW(47)
KW(48)
KW(49)
KW(50)
KW(51)
KW(52)
KW(53)
KW(54)
KW(55)
KW(56)
KW(57)
KW(58)
KW(59)
KW(60)
KW(61)
KW(62)
KW(63)
KW(64)
KW(65)
KW(66)
KW(67)
KW(68)
KW(69)
KW(70)
KW(71)
KW(72)
KW(73)
KW(74)
KW(75)
KW(76)
KW(77)
KW(78)
KW(79)
KW(80)
KW(81)
KW(82)
KW(83)
KW(84)
KW(85)
KW(86)
KW(87)
KW(88)
KW(89)
KW(90)
KW(91)
KW(92)
KW(93)
KW(94)
KW(95)
KW(96)
KW(97)
KW(98)
KW(99)
KW(100)
KW(101)
KW(102)
KW(103)
KW(104)
KW(105)
KW(106)
KW(107)
KW(108)
KW(109)
KW(110)
KW(111)
KW(112)
KW(113)
KW(114)
KW(115)
KW(116)
KW(117)
KW(118)
KW(119)
KW(120)
KW(121)
KW(122)
KW(123)
KW(124)
KW(125)
KW(126)
KW(127)
KW(128)
KW(129)
KW(130)
KW(131)
KW(132)
KW(133)
KW(134)
KW(135)
KW(136)
KW(137)
KW(138)
KW(139)
KW(140)
KW(141)
KW(142)
KW(143)
KW(144)
KW(145)
KW(146)
KW(147)
KW(148)
KW(149)
KW(150)
KW(151)
KW(152)
KW(153)
KW(154)
KW(155)
KW(156)
KW(157)
KW(158)
KW(159)
static void *const g_kw[KMT_SLOTS] = {(void *)kw0, (void *)kw1, (void *)kw2, (void *)kw3, (void *)kw4, (void *)kw5, (void *)kw6, (void *)kw7, (void *)kw8, (void *)kw9, (void *)kw10, (void *)kw11, (void *)kw12, (void *)kw13, (void *)kw14, (void *)kw15, (void *)kw16, (void *)kw17, (void *)kw18, (void *)kw19, (void *)kw20, (void *)kw21, (void *)kw22, (void *)kw23, (void *)kw24, (void *)kw25, (void *)kw26, (void *)kw27, (void *)kw28, (void *)kw29, (void *)kw30, (void *)kw31, (void *)kw32, (void *)kw33, (void *)kw34, (void *)kw35, (void *)kw36, (void *)kw37, (void *)kw38, (void *)kw39, (void *)kw40, (void *)kw41, (void *)kw42, (void *)kw43, (void *)kw44, (void *)kw45, (void *)kw46, (void *)kw47, (void *)kw48, (void *)kw49, (void *)kw50, (void *)kw51, (void *)kw52, (void *)kw53, (void *)kw54, (void *)kw55, (void *)kw56, (void *)kw57, (void *)kw58, (void *)kw59, (void *)kw60, (void *)kw61, (void *)kw62, (void *)kw63, (void *)kw64, (void *)kw65, (void *)kw66, (void *)kw67, (void *)kw68, (void *)kw69, (void *)kw70, (void *)kw71, (void *)kw72, (void *)kw73, (void *)kw74, (void *)kw75, (void *)kw76, (void *)kw77, (void *)kw78, (void *)kw79, (void *)kw80, (void *)kw81, (void *)kw82, (void *)kw83, (void *)kw84, (void *)kw85, (void *)kw86, (void *)kw87, (void *)kw88, (void *)kw89, (void *)kw90, (void *)kw91, (void *)kw92, (void *)kw93, (void *)kw94, (void *)kw95, (void *)kw96, (void *)kw97, (void *)kw98, (void *)kw99, (void *)kw100, (void *)kw101, (void *)kw102, (void *)kw103, (void *)kw104, (void *)kw105, (void *)kw106, (void *)kw107, (void *)kw108, (void *)kw109, (void *)kw110, (void *)kw111, (void *)kw112, (void *)kw113, (void *)kw114, (void *)kw115, (void *)kw116, (void *)kw117, (void *)kw118, (void *)kw119, (void *)kw120, (void *)kw121, (void *)kw122, (void *)kw123, (void *)kw124, (void *)kw125, (void *)kw126, (void *)kw127, (void *)kw128, (void *)kw129, (void *)kw130, (void *)kw131, (void *)kw132, (void *)kw133, (void *)kw134, (void *)kw135, (void *)kw136, (void *)kw137, (void *)kw138, (void *)kw139, (void *)kw140, (void *)kw141, (void *)kw142, (void *)kw143, (void *)kw144, (void *)kw145, (void *)kw146, (void *)kw147, (void *)kw148, (void *)kw149, (void *)kw150, (void *)kw151, (void *)kw152, (void *)kw153, (void *)kw154, (void *)kw155, (void *)kw156, (void *)kw157, (void *)kw158, (void *)kw159};
static FARPROC wrap_kmt(FARPROC real, const char *name)
{
    LONG i = InterlockedIncrement(&g_kmtCount) - 1;
    if (!real || i >= KMT_SLOTS)
        return real;
    g_kmt[i] = (void *)real;
    g_kmtn[i] = name;
    return (FARPROC)g_kw[i];
}

static FARPROC WINAPI hook_GetProcAddress(HMODULE m, LPCSTR name)
{
    if ((ULONG_PTR)name > 0xFFFF) {
        if (strcmp(name, "EnumDisplayDevicesA") == 0)
            return (FARPROC)hook_EnumDisplayDevicesA;
        if (strcmp(name, "D3DKMTOpenAdapterFromHdc") == 0)
            return (FARPROC)hook_OpenAdapterFromHdc;
        if (strcmp(name, "D3DKMTOpenAdapterFromGdiDisplayName") == 0)
            return (FARPROC)hook_OpenAdapterFromGdiDisplayName;
        if (pWaitVblank && strcmp(name, "D3DKMTWaitForVerticalBlankEvent") == 0)
            return (FARPROC)hook_WaitForVerticalBlankEvent;
        if (strcmp(name, "D3DKMTCloseAdapter") == 0)
            return (FARPROC)hook_CloseAdapter;
        if (g_trace && strncmp(name, "D3DKMT", 6) == 0)
            return wrap_kmt(GetProcAddress(m, name), name);
    }
    return GetProcAddress(m, name);
}

static void patch_imports(BYTE *base)
{
    IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    IMAGE_DATA_DIRECTORY dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!dir.VirtualAddress)
        return;
    for (IMAGE_IMPORT_DESCRIPTOR *d = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir.VirtualAddress); d->Name; d++) {
        if (!d->OriginalFirstThunk)
            continue;
        IMAGE_THUNK_DATA *names = (IMAGE_THUNK_DATA *)(base + d->OriginalFirstThunk);
        IMAGE_THUNK_DATA *slots = (IMAGE_THUNK_DATA *)(base + d->FirstThunk);
        for (; names->u1.AddressOfData; names++, slots++) {
            if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal))
                continue;
            const char *fn = (const char *)((IMAGE_IMPORT_BY_NAME *)(base + names->u1.AddressOfData))->Name;
            void *hook = NULL;
            if (strcmp(fn, "GetProcAddress") == 0)
                hook = (void *)hook_GetProcAddress;
            else if (strcmp(fn, "EnumDisplayDevicesA") == 0)
                hook = (void *)hook_EnumDisplayDevicesA;
            if (!hook)
                continue;
            DWORD old;
            if (VirtualProtect(&slots->u1.Function, sizeof(void *), PAGE_READWRITE, &old)) {
                slots->u1.Function = (ULONG_PTR)hook;
                VirtualProtect(&slots->u1.Function, sizeof(void *), old, &old);
                InterlockedIncrement(&g_iatPatched);
                trace("patched %s!%s", (const char *)(base + d->Name), fn);
            }
        }
    }
}

static BOOL WINAPI real_entry_stub(HINSTANCE h, DWORD reason, void *reserved)
{
    if (reason == DLL_PROCESS_ATTACH)
        patch_imports((BYTE *)h);
    return g_realEntry(h, reason, reserved);
}

static VOID CALLBACK on_dll(ULONG reason, const LDR_NOTIFY_DATA *data, void *ctx)
{
    (void)ctx;
    if (reason != 1 || !data->BaseDllName || _wcsnicmp(data->BaseDllName->Buffer, REAL_NAME, data->BaseDllName->Length / 2) != 0)
        return;
    PEB *peb = NtCurrentTeb()->ProcessEnvironmentBlock;
    LIST_ENTRY *head = &peb->Ldr->InMemoryOrderModuleList;
    for (LIST_ENTRY *l = head->Flink; l != head; l = l->Flink) {
        LDR_DATA_TABLE_ENTRY *e = CONTAINING_RECORD(l, LDR_DATA_TABLE_ENTRY, InMemoryOrderLinks);
        if (e->DllBase == data->DllBase) {
            g_realEntry = (PFN_DLLMAIN)e->Reserved3[0];
            e->Reserved3[0] = (void *)real_entry_stub;
            g_entrySwapped = 1;
            return;
        }
    }
    trace("loader entry for the real ICD not found");
}


static PFN_vkGetInstanceProcAddr real_icd_gipa;
static PFN_vkGetDeviceProcAddr real_gdpa;
static PFN_vkCreateSwapchainKHR real_csc;

static VkResult VKAPI_CALL bridge_CreateSwapchain(VkDevice d, const VkSwapchainCreateInfoKHR *ci, const VkAllocationCallbacks *a, VkSwapchainKHR *sc)
{
    VkResult r = real_csc(d, ci, a, sc);
    if (r == VK_ERROR_INITIALIZATION_FAILED && ci->presentMode != VK_PRESENT_MODE_FIFO_KHR && real_gdpa) {
        VkSwapchainCreateInfoKHR fifo = *ci;
        fifo.presentMode = VK_PRESENT_MODE_FIFO_KHR;
        VkSwapchainKHR tmp;
        VkResult rf = real_csc(d, &fifo, a, &tmp);
        if (rf == VK_SUCCESS) {
            ((PFN_vkDestroySwapchainKHR)real_gdpa(d, "vkDestroySwapchainKHR"))(d, tmp, a);
            r = real_csc(d, ci, a, sc);
        }
        trace("vkCreateSwapchainKHR retried after a composed swapchain: fifo %d, retry %d", rf, r);
    }
    char chain[160] = "";
    for (const VkBaseInStructure *b = (const VkBaseInStructure *)ci->pNext; b; b = b->pNext) {
        char one[16];
        _snprintf_s(one, sizeof one, _TRUNCATE, " %d", b->sType);
        strcat_s(chain, sizeof chain, one);
    }
    trace("vkCreateSwapchainKHR -> %d: flags 0x%x min %u fmt %d cs %d %ux%u layers %u usage 0x%x sharing %d qf %u pre %d alpha %d mode %d clipped %u old %llx chain%s",
          r, ci->flags, ci->minImageCount, ci->imageFormat, ci->imageColorSpace, ci->imageExtent.width, ci->imageExtent.height,
          ci->imageArrayLayers, ci->imageUsage, ci->imageSharingMode, ci->queueFamilyIndexCount, ci->preTransform,
          ci->compositeAlpha, ci->presentMode, ci->clipped, (unsigned long long)ci->oldSwapchain, chain);
    return r;
}

static PFN_vkVoidFunction VKAPI_CALL bridge_GetDeviceProcAddr(VkDevice d, const char *name)
{
    PFN_vkVoidFunction f = real_gdpa(d, name);
    if (f && strcmp(name, "vkCreateSwapchainKHR") == 0) {
        real_csc = (PFN_vkCreateSwapchainKHR)f;
        return (PFN_vkVoidFunction)bridge_CreateSwapchain;
    }
    return f;
}

static PFN_vkVoidFunction VKAPI_CALL bridge_icdGetInstanceProcAddr(VkInstance i, const char *name)
{
    PFN_vkVoidFunction f = real_icd_gipa(i, name);
    if (f && strcmp(name, "vkGetDeviceProcAddr") == 0) {
        real_gdpa = (PFN_vkGetDeviceProcAddr)f;
        return (PFN_vkVoidFunction)bridge_GetDeviceProcAddr;
    }
    if (f && strcmp(name, "vkCreateSwapchainKHR") == 0) {
        real_csc = (PFN_vkCreateSwapchainKHR)f;
        return (PFN_vkVoidFunction)bridge_CreateSwapchain;
    }
    return f;
}

static BOOL CALLBACK init(INIT_ONCE *once, void *param, void **ctx)
{
    (void)once; (void)param; (void)ctx;
    read_trace();
    HMODULE gdi = GetModuleHandleW(L"gdi32.dll");
    if (!gdi)
        gdi = LoadLibraryW(L"gdi32.dll");
    pEnum2 = (PFN_ENUM2)GetProcAddress(gdi, "D3DKMTEnumAdapters2");
    pQuery = (PFN_QUERY)GetProcAddress(gdi, "D3DKMTQueryAdapterInfo");
    pFromHdc = (PFN_FROMHDC)GetProcAddress(gdi, "D3DKMTOpenAdapterFromHdc");
    pFromLuid = (PFN_FROMLUID)GetProcAddress(gdi, "D3DKMTOpenAdapterFromLuid");
    pClose = (PFN_CLOSE)GetProcAddress(gdi, "D3DKMTCloseAdapter");
    pFromGdiName = (PFN_FROMGDINAME)GetProcAddress(gdi, "D3DKMTOpenAdapterFromGdiDisplayName");
    pWaitVblank = (PFN_WAITVBLANK)GetProcAddress(gdi, "D3DKMTWaitForVerticalBlankEvent");
    find_pv_adapter();

    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    PFN_LDR_REGISTER reg = (PFN_LDR_REGISTER)GetProcAddress(ntdll, "LdrRegisterDllNotification");
    PFN_LDR_UNREGISTER unreg = (PFN_LDR_UNREGISTER)GetProcAddress(ntdll, "LdrUnregisterDllNotification");
    void *cookie = NULL;
    if (g_havePv && reg)
        reg(0, on_dll, NULL, &cookie);

    wchar_t path[MAX_PATH];
    DWORD n = GetModuleFileNameW(g_self, path, MAX_PATH);
    wchar_t *slash = wcsrchr(path, L'\\');
    if (n && slash) {
        slash[1] = 0;
        wcscat_s(path, MAX_PATH, REAL_NAME);
        g_real = LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    }
    if (cookie)
        unreg(cookie);
    // The real driver keeps calling into this module (its entry point and patched imports), and Vulkan's loader
    // frees its driver when the instance ends, so this module stays loaded as long as the real one.
    HMODULE pinned;
    if (g_real)
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, (LPCWSTR)(void *)init, &pinned);
    if (g_real)
        for (int i = 0; i < EXPORT_COUNT; i++)
        {
            g_fn[i] = (void *)GetProcAddress(g_real, g_names[i]);
            if (g_fn[i] && strcmp(g_names[i], "vk_icdGetInstanceProcAddr") == 0) {
                real_icd_gipa = (PFN_vkGetInstanceProcAddr)g_fn[i];
                g_fn[i] = (void *)bridge_icdGetInstanceProcAddr;
            }
        }
    trace("init: pv %d luid %08lx:%08lx device 0x%04x, real %p (err %lu), entry swapped %ld, imports patched %ld, "
         "displays rewritten %ld, adapters swapped %ld",
         g_havePv, g_pvLuid.HighPart, g_pvLuid.LowPart, g_pvDevice, (void *)g_real, g_real ? 0 : GetLastError(),
         g_entrySwapped, g_iatPatched, g_displaysRewritten, g_adaptersSwapped);
    return TRUE;
}

void *__stdcall bridge_resolve(int i)
{
    InitOnceExecuteOnce(&g_once, init, NULL, NULL);
    return g_fn[i];
}

// Marks the DLL as GpuVM's bridge, so it is never taken for NVIDIA's own.
__declspec(dllexport) unsigned int __cdecl gpuvm_gl_bridge(void)
{
    return 0x47504C01;
}

BOOL WINAPI DllMain(HINSTANCE h, DWORD reason, void *reserved)
{
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        g_self = h;
        DisableThreadLibraryCalls(h);
    }
    return TRUE;
}
