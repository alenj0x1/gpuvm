using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

// Unbuffered, write-through disk probe run inside the guest: sequential 1 MB write/read, then random 4 KB read and
// write for a fixed time. Returns MB/s, MB/s, read IOPS, read p50/p99 ms, write IOPS, write p50/p99 ms.
public static class Lab064Bench
{
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr sec, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool WriteFile(SafeFileHandle h, IntPtr buffer, uint count, out uint done, IntPtr overlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool ReadFile(SafeFileHandle h, IntPtr buffer, uint count, out uint done, IntPtr overlapped);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetFilePointerEx(SafeFileHandle h, long distance, out long position, uint method);
    [DllImport("kernel32.dll")]
    static extern IntPtr VirtualAlloc(IntPtr address, UIntPtr size, uint type, uint protect);
    [DllImport("kernel32.dll")]
    static extern bool VirtualFree(IntPtr address, UIntPtr size, uint type);

    const uint Read = 0x80000000, Write = 0x40000000, NoBuffering = 0x20000000, WriteThrough = 0x80000000;

    static SafeFileHandle Open(string path, bool create)
    {
        var h = CreateFile(path, Read | Write, 0, IntPtr.Zero, create ? 2u : 3u, NoBuffering | WriteThrough, IntPtr.Zero);
        if (h.IsInvalid) throw new System.ComponentModel.Win32Exception();
        return h;
    }

    static void Check(bool ok) { if (!ok) throw new System.ComponentModel.Win32Exception(); }

    static double[] Random4K(string path, long blocks, int seconds, bool write, IntPtr buffer, Random rnd)
    {
        var lat = new List<double>();
        uint n; long pos;
        using (var h = Open(path, false))
        {
            var clock = Stopwatch.StartNew();
            while (clock.Elapsed.TotalSeconds < seconds)
            {
                long offset = (long)(rnd.NextDouble() * blocks) * 4096;
                Check(SetFilePointerEx(h, offset, out pos, 0));
                long t0 = Stopwatch.GetTimestamp();
                Check(write ? WriteFile(h, buffer, 4096, out n, IntPtr.Zero) : ReadFile(h, buffer, 4096, out n, IntPtr.Zero));
                lat.Add((Stopwatch.GetTimestamp() - t0) * 1000.0 / Stopwatch.Frequency);
            }
        }
        lat.Sort();
        return new double[] { lat.Count / (double)seconds, lat[lat.Count / 2], lat[(int)(lat.Count * 0.99)] };
    }

    public static double[] Run(string path, int megabytes, int randomSeconds)
    {
        uint block = 1 << 20;
        IntPtr buffer = VirtualAlloc(IntPtr.Zero, (UIntPtr)block, 0x3000, 4);
        try
        {
            var rnd = new Random(64);
            var fill = new byte[block];
            rnd.NextBytes(fill);
            Marshal.Copy(fill, 0, buffer, (int)block);
            uint n;
            var sw = Stopwatch.StartNew();
            using (var h = Open(path, true)) for (int i = 0; i < megabytes; i++) Check(WriteFile(h, buffer, block, out n, IntPtr.Zero));
            double write = megabytes / sw.Elapsed.TotalSeconds;
            sw.Restart();
            using (var h = Open(path, false)) for (int i = 0; i < megabytes; i++) Check(ReadFile(h, buffer, block, out n, IntPtr.Zero));
            double read = megabytes / sw.Elapsed.TotalSeconds;
            long blocks = (long)megabytes * 256;
            var rr = Random4K(path, blocks, randomSeconds, false, buffer, rnd);
            var rw = Random4K(path, blocks, randomSeconds, true, buffer, rnd);
            return new double[] { write, read, rr[0], rr[1], rr[2], rw[0], rw[1], rw[2] };
        }
        finally { VirtualFree(buffer, UIntPtr.Zero, 0x8000); }
    }
}
