# Runs inside the machine (Windows PowerShell 5.1, as the agent user): which display adapters Windows has, and whether
# Direct3D 11 runs on the GPU shared from the PC. A hardware device is made on the PC GPU's own adapter, a texture is
# cleared to a known color on it and read back: that color comes only from the GPU doing the work.
# Prints KEY=value lines.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class GpuProbe {
  [DllImport("dxgi.dll")] static extern int CreateDXGIFactory1(ref Guid riid, out IntPtr f);
  [DllImport("d3d11.dll")] static extern int D3D11CreateDevice(IntPtr adapter, int driverType, IntPtr software, uint flags, IntPtr levels, uint n, uint sdk, out IntPtr device, out int level, out IntPtr context);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct AdapterDesc1 {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Description;
    public uint VendorId, DeviceId, SubSysId, Revision; public UIntPtr DedicatedVideoMemory, DedicatedSystemMemory, SharedSystemMemory; public uint LuidLow; public int LuidHigh; public uint Flags; }
  [StructLayout(LayoutKind.Sequential)] struct Tex2D { public uint Width, Height, MipLevels, ArraySize, Format, SampleCount, SampleQuality, Usage, BindFlags, CpuAccess, MiscFlags; }
  [StructLayout(LayoutKind.Sequential)] struct Mapped { public IntPtr Data; public uint RowPitch, DepthPitch; }
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int EnumAdapters1(IntPtr self, uint i, out IntPtr a);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int GetDesc1(IntPtr self, out AdapterDesc1 d);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate uint Release(IntPtr self);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int CreateTexture2D(IntPtr self, ref Tex2D d, IntPtr init, out IntPtr t);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int CreateRtv(IntPtr self, IntPtr res, IntPtr desc, out IntPtr v);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate void ClearRtv(IntPtr self, IntPtr v, float[] c);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate void CopyResource(IntPtr self, IntPtr dst, IntPtr src);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int Map(IntPtr self, IntPtr res, uint sub, int type, uint flags, out Mapped m);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate void Unmap(IntPtr self, IntPtr res, uint sub);
  static T F<T>(IntPtr o, int slot) { return (T)(object)Marshal.GetDelegateForFunctionPointer(Marshal.ReadIntPtr(Marshal.ReadIntPtr(o), slot * IntPtr.Size), typeof(T)); }
  static void Rel(IntPtr o) { if (o != IntPtr.Zero) F<Release>(o, 2)(o); }

  public static AdapterDesc1[] Adapters() {
    var iid = new Guid("770aae78-f26f-4dba-a829-253c83d1b387"); IntPtr f; Check(CreateDXGIFactory1(ref iid, out f), "CreateDXGIFactory1");
    var list = new System.Collections.Generic.List<AdapterDesc1>();
    for (uint i = 0; ; i++) { IntPtr a; if (F<EnumAdapters1>(f, 12)(f, i, out a) != 0) break; AdapterDesc1 d; F<GetDesc1>(a, 10)(a, out d); list.Add(d); Rel(a); }
    Rel(f); return list.ToArray();
  }

  // Clears a 4x4 texture on adapter `index` to (64,128,192,255) and reads one pixel back: "level,r,g,b,a".
  public static string ClearAndRead(uint index) {
    var iid = new Guid("770aae78-f26f-4dba-a829-253c83d1b387"); IntPtr f; Check(CreateDXGIFactory1(ref iid, out f), "CreateDXGIFactory1");
    IntPtr a; Check(F<EnumAdapters1>(f, 12)(f, index, out a), "EnumAdapters1");
    IntPtr dev = IntPtr.Zero, ctx = IntPtr.Zero, tex = IntPtr.Zero, rtv = IntPtr.Zero, stage = IntPtr.Zero; int level;
    try {
      Check(D3D11CreateDevice(a, 0, IntPtr.Zero, 0, IntPtr.Zero, 0, 7, out dev, out level, out ctx), "D3D11CreateDevice");
      var d = new Tex2D { Width = 4, Height = 4, MipLevels = 1, ArraySize = 1, Format = 28, SampleCount = 1, Usage = 0, BindFlags = 0x20 };
      Check(F<CreateTexture2D>(dev, 5)(dev, ref d, IntPtr.Zero, out tex), "CreateTexture2D");
      Check(F<CreateRtv>(dev, 9)(dev, tex, IntPtr.Zero, out rtv), "CreateRenderTargetView");
      d.Usage = 3; d.BindFlags = 0; d.CpuAccess = 0x20000;
      Check(F<CreateTexture2D>(dev, 5)(dev, ref d, IntPtr.Zero, out stage), "CreateTexture2D staging");
      F<ClearRtv>(ctx, 50)(ctx, rtv, new float[] { 64f / 255, 128f / 255, 192f / 255, 1f });
      F<CopyResource>(ctx, 47)(ctx, stage, tex);
      Mapped m; Check(F<Map>(ctx, 14)(ctx, stage, 0, 1, 0, out m), "Map");
      byte[] px = new byte[4]; Marshal.Copy(m.Data, px, 0, 4);
      F<Unmap>(ctx, 15)(ctx, stage, 0);
      return string.Format("{0:X},{1},{2},{3},{4}", level, px[0], px[1], px[2], px[3]);
    } finally { Rel(stage); Rel(rtv); Rel(tex); Rel(ctx); Rel(dev); Rel(a); Rel(f); }
  }
  static void Check(int hr, string what) { if (hr < 0) throw new Exception(what + " failed: 0x" + hr.ToString("X8")); }
}
'@
$all = [GpuProbe]::Adapters()
"ADAPTERS=" + (($all | ForEach-Object { '{0} [{1:X4}:{2:X4} {3} MB]' -f $_.Description.Trim(), $_.VendorId, $_.DeviceId, [int]([uint64]$_.DedicatedVideoMemory / 1MB) }) -join '; ')
"PNP=" + ((Get-PnpDevice -Class Display -PresentOnly | ForEach-Object { '{0} ({1}, {2})' -f $_.FriendlyName, $_.Status, ($_.InstanceId -split '\\')[1] }) -join '; ')
$gpu = -1
for ($i = 0; $i -lt $all.Count; $i++) { if (($all[$i].Flags -band 2) -eq 0 -and $all[$i].Description -notlike 'Microsoft*') { $gpu = $i; break } }
"GPU=" + $(if ($gpu -ge 0) { $all[$gpu].Description.Trim() } else { '' })
if ($gpu -ge 0) { try { "D3D=" + [GpuProbe]::ClearAndRead([uint32]$gpu) } catch { "D3D=error " + $_.Exception.InnerException.Message + $_.Exception.Message } }
