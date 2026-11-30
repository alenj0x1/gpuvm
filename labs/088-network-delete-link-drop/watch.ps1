param(
    [Parameter(Mandatory)] [string] $Out,
    [string] $Adapter = 'Ethernet',
    [int] $Seconds = 3600,
    [string] $StopFile = ''
)
# Samples every 100 ms what a person would notice: the adapter's link, whether a default route exists and whether
# the gateway answers. Writes a line only on a change (plus a heartbeat every 5 s) to keep its own cost low.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Linq;
using System.Net;
using System.Net.NetworkInformation;
using System.Runtime.InteropServices;
public static class Lab088 {
    [DllImport("iphlpapi.dll")] static extern int GetBestInterface(uint dest, out uint index);
    public static long Now() { return DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(); }
    public static string Sample(string name, Ping ping) {
        var nic = NetworkInterface.GetAllNetworkInterfaces().FirstOrDefault(n => n.Name == name);
        string link = nic == null ? "absent" : nic.OperationalStatus.ToString();
        string gw = "-";
        if (nic != null) {
            var g = nic.GetIPProperties().GatewayAddresses.Select(a => a.Address).FirstOrDefault(a => a.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork);
            if (g != null) gw = g.ToString();
        }
        uint idx;
        string route = GetBestInterface(BitConverter.ToUInt32(IPAddress.Parse("1.1.1.1").GetAddressBytes(), 0), out idx) == 0 ? idx.ToString() : "none";
        string answer = "-";
        if (gw != "-") {
            try { answer = ping.Send(gw, 80).Status == IPStatus.Success ? "ok" : "lost"; } catch { answer = "err"; }
        }
        return link + "," + route + "," + gw + "," + answer;
    }
}
'@
$ping = [System.Net.NetworkInformation.Ping]::new()
$pnp = (Get-NetAdapter -Name $Adapter).PnPDeviceID
"unix_ms,link,route_if,gateway,gateway_answer,last_arrival,samples" | Out-File -FilePath $Out -Encoding utf8
$last = ''; $beat = 0; $n = 0; $arrival = ''; $nextArrival = 0
$end = [Lab088]::Now() + $Seconds * 1000
while ([Lab088]::Now() -lt $end) {
    if ($StopFile -and (Test-Path $StopFile)) { break }
    $now = [Lab088]::Now()
    if ($now -ge $nextArrival) {
        $arrival = (Get-PnpDeviceProperty -InstanceId $pnp -KeyName DEVPKEY_Device_LastArrivalDate).Data.ToUniversalTime().ToString('o')
        $nextArrival = $now + 2000
    }
    $s = [Lab088]::Sample($Adapter, $ping) + ",$arrival"; $n++
    if ($s -ne $last -or $now -ge $beat) {
        "$now,$s,$n" | Out-File -FilePath $Out -Append -Encoding utf8
        $last = $s; $beat = $now + 5000
    }
    $spent = [Lab088]::Now() - $now
    if ($spent -lt 100) { Start-Sleep -Milliseconds (100 - $spent) }
}
