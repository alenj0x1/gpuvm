# What keeps a machine apart from this PC: no GPU unless asked (and a picture without it), the viewer in a sandbox of
# its own, a Windows password of its own, and a network that reaches the internet but not this PC, its LAN or its
# router's public address. Ends with a second disposable that asks for the GPU.
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class E2EToken {
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint a, bool i, int pid);
  [DllImport("advapi32.dll")] static extern bool OpenProcessToken(IntPtr p, uint a, out IntPtr t);
  [DllImport("advapi32.dll")] static extern bool GetTokenInformation(IntPtr t, int c, out int v, int l, out int r);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public static int IsAppContainer(int pid) {
    IntPtr p = OpenProcess(0x1000, false, pid); if (p == IntPtr.Zero) return -1;
    IntPtr t; int v = -1, r;
    if (OpenProcessToken(p, 0x8, out t)) { if (!GetTokenInformation(t, 29, out v, 4, out r)) v = -1; CloseHandle(t); }
    CloseHandle(p); return v;
  }
}
'@ -ErrorAction SilentlyContinue

function Invoke-Guest($Ctx, [string]$Vm, [string]$Command) { Invoke-Tool $Ctx.Mcp 'run' @{ machine = $Vm; command = $Command; intent = 'Checking isolation'; timeoutSeconds = 60 } }
function Get-Line([string]$Text, [string]$Key) { $m = [regex]::Match($Text, "(?m)^$Key=(.*)$"); if ($m.Success) { $m.Groups[1].Value.Trim() } else { $null } }

function Test-Suite($Ctx) {
    $vm = Use-Machine $Ctx
    $s = Screen
    Start-Sleep -Seconds 2
    Check 'a machine without the GPU shows its picture' ([E2E]::ProcessNameAt([int]($s.Width / 2), [int]($s.Height / 2)) -eq 'GpuVMViewer') "at the center: $([E2E]::ProcessNameAt([int]($s.Width / 2), [int]($s.Height / 2)))"

    $hostGpu = @(Get-CimInstance Win32_VideoController | Where-Object Name -match 'NVIDIA|AMD|Radeon|Intel' | ForEach-Object Name)
    $t = Invoke-Guest $Ctx $vm '"GPUS=" + ((Get-CimInstance Win32_VideoController | ForEach-Object Name) -join ";")'
    $gpus = Get-Line $t 'GPUS'
    $leak = @($hostGpu | Where-Object { $gpus -and $gpus.Contains($_) })
    Check 'a disposable has no GPU unless the agent asks for it' ($null -ne $gpus -and -not $leak.Count) "guest: $gpus; PC: $($hostGpu -join ';')"

    # The viewer: a sandbox of its own (AppContainer named after this machine), not a shared one.
    $box = Get-GpuVMViewerSandbox -Name $vm -ErrorAction SilentlyContinue
    $boxText = ($box | ConvertTo-Json -Compress -Depth 5)
    Check 'the machine has a viewer sandbox of its own' ($boxText -match 'GpuVM\.Viewer\.[0-9a-fA-F]{8,}') $boxText
    $viewers = @(Get-Process GpuVMViewer -ErrorAction SilentlyContinue)
    $contained = @($viewers | Where-Object { [E2EToken]::IsAppContainer($_.Id) -eq 1 })
    Check 'the viewer runs inside an AppContainer' ($viewers.Count -and $contained.Count -eq $viewers.Count) "$($contained.Count) of $($viewers.Count) viewers contained"

    # Its Windows password: set for this copy (not the template's), kept out of the registry's plain text.
    $t = Invoke-Guest $Ctx $vm @'
$w = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
$u = Get-LocalUser -Name $w.DefaultUserName -ErrorAction SilentlyContinue
"AUTO=" + $w.AutoAdminLogon
"PLAIN=" + [bool]$w.DefaultPassword
"SETAGO=" + [int]((Get-Date) - $u.PasswordLastSet).TotalMinutes
'@
    $ago = Get-Line $t 'SETAGO'
    Check 'the copy got a Windows password of its own when it was made' ($ago -match '^\d+$' -and [int]$ago -le 120) "password set $ago min ago"
    Check 'the password is not in the registry as plain text' ((Get-Line $t 'PLAIN') -eq 'False') "DefaultPassword present: $(Get-Line $t 'PLAIN')"
    Check 'the machine still signs in by itself' ((Get-Line $t 'AUTO') -eq '1') "AutoAdminLogon: $(Get-Line $t 'AUTO')"

    # The network: the internet works; this PC, its LAN, its router and the router's public address don't.
    $route = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Sort-Object RouteMetric | Select-Object -First 1
    $gw = $route.NextHop
    $lan = (Get-NetIPAddress -AddressFamily IPv4 -InterfaceIndex $route.InterfaceIndex -ErrorAction SilentlyContinue | Select-Object -First 1).IPAddress
    $wan = try { (Invoke-RestMethod 'https://api.ipify.org' -TimeoutSec 8).Trim() } catch { $null }
    $port = 47000 + (Get-Random -Maximum 900)
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Any, $port)
    $null = New-NetFirewallRule -DisplayName "gpuvm-e2e-$port" -Direction Inbound -Protocol TCP -LocalPort $port -Action Allow -ErrorAction SilentlyContinue
    $listener.Start()
    try {
        $targets = @(@($lan, $gw, $wan) | Where-Object { $_ })
        # The machine's relay accepts every connection at once and decides afterwards: only an answer proves a path.
        $probe = @"
function Try-Tcp(`$ip, `$p) { `$c = [Net.Sockets.TcpClient]::new(); try { if (-not (`$c.ConnectAsync(`$ip, `$p).Wait(8000) -and `$c.Connected)) { return `$false }; `$s = `$c.GetStream(); `$s.ReadTimeout = 8000; `$b = [Text.Encoding]::ASCII.GetBytes("GET / HTTP/1.0``r``nHost: `$ip``r``n``r``n"); `$s.Write(`$b, 0, `$b.Length); `$s.Read((New-Object byte[] 16), 0, 16) -gt 0 } catch { `$false } finally { `$c.Dispose() } }
"NET=" + (Try-Tcp 'www.msftconnecttest.com' 80)
foreach (`$t in '$($targets -join "','")') { "T_`$(`$t -replace '\.','_')=" + ((Try-Tcp `$t $port) -or (Try-Tcp `$t 80)) }
"@
        $t = Invoke-Guest $Ctx $vm $probe
        Check 'the machine reaches the internet' ((Get-Line $t 'NET') -eq 'True') "internet: $(Get-Line $t 'NET')"
        foreach ($pair in @(@('this PC''s LAN address', $lan), @('the router', $gw), @('the network''s public address', $wan))) {
            if (-not $pair[1]) { Check "the machine can't reach $($pair[0])" $false 'address not found on the PC'; continue }
            $got = Get-Line $t "T_$($pair[1] -replace '\.', '_')"
            Check "the machine can't reach $($pair[0])" ($got -eq 'False') "$($pair[1]): $got"
        }
        Check 'nothing from the machine arrived at this PC' (-not $listener.Pending()) "listener on $port"
    }
    finally {
        $listener.Stop()
        Remove-NetFirewallRule -DisplayName "gpuvm-e2e-$port" -ErrorAction SilentlyContinue
    }

    # A disposable that asks for the GPU gets it, or a clear refusal when this PC's Windows lacks the fix it needs.
    $created = Invoke-Tool $Ctx.Mcp 'create_disposable' @{ template = $Ctx.Template; task = 'End-to-end GPU check'; gpu = $true; memoryGB = 4 }
    $g = [regex]::Match($created, "$($Ctx.Template)-[0-9a-f]{6}").Value
    try {
        if ($created -match '^Created disposable machine' -and $g) {
            $t = Invoke-Guest $Ctx $g '"GPUS=" + ((Get-CimInstance Win32_VideoController | ForEach-Object Name) -join ";")'
            $gg = Get-Line $t 'GPUS'
            Check 'a disposable that asks for the GPU gets this PC''s GPU' ([bool]@($hostGpu | Where-Object { $gg -and $gg.Contains($_) }).Count) "guest: $gg"
        }
        else {
            Check 'asking for the GPU is refused only with a clear reason' ($created -match 'update|fix|security|CVE|Windows') $created
        }
    }
    finally {
        if ($g) {
            $null = Invoke-Tool $Ctx.Mcp 'destroy' @{ machine = $g }
            $gone = Wait-For { -not @(Get-GpuVM -Name $g -ErrorAction SilentlyContinue | Where-Object Name).Count } 30
            Check 'the GPU disposable is gone' ([bool]$gone) $g
        }
    }
}
