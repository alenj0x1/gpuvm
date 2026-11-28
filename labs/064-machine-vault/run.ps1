# Lab 064: can a GpuVM machine (GPU-P) live inside an encrypted vault (a VHDX with BitLocker, password protector),
# stay unreachable while locked and come back intact when unlocked? What does it cost?
#   pwsh -NoProfile -File labs/064-machine-vault/run.ps1 -Phase Vault   # container only: create, encrypt, lock, unlock (~1 min)
#   pwsh -NoProfile -File labs/064-machine-vault/run.ps1 -Phase Full    # with a copy of normal-tpl (~20 min)
# Needs an elevated shell. Takes C:\GpuVM\.lab-lock for the whole run and always leaves nothing behind.
param([ValidateSet('Vault', 'Full')][string]$Phase = 'Vault', [string]$Template = 'normal-tpl', [int]$BenchMB = 1024,
    [int]$RandomSeconds = 10, [int]$Rounds = 2)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$out = Join-Path $here 'out'; New-Item -ItemType Directory -Force $out | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$logFile = Join-Path $out "run-$Phase-$stamp.log"
$jsonFile = Join-Path $out "run-$Phase-$stamp.json"
$lock = 'C:\GpuVM\.lab-lock'
$work = 'C:\GpuVM\.lab064'
$mnt = Join-Path $work 'mnt'
$vaultFile = Join-Path $work 'vault.vhdx'
$name = 'lab064-vault'
$result = [ordered]@{ phase = $Phase; started = (Get-Date).ToString('o'); steps = [ordered]@{}; bench = @(); errors = @() }
$t0 = [Diagnostics.Stopwatch]::StartNew()

function Log([string]$Text) { $line = "{0:HH:mm:ss} [{1,6:N1}s] {2}" -f (Get-Date), $t0.Elapsed.TotalSeconds, $Text; Add-Content $logFile $line; Write-Host $line }
function Step([string]$Key, [scriptblock]$Body) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Log "-> $Key"
    $value = & $Body
    $result.steps[$Key] = [ordered]@{ seconds = [math]::Round($sw.Elapsed.TotalSeconds, 2); value = $value }
    Log "<- $Key $([math]::Round($sw.Elapsed.TotalSeconds, 2)) s $(($value | ConvertTo-Json -Compress -Depth 4))"
}
function Save-Result { $result.ended = (Get-Date).ToString('o'); $result | ConvertTo-Json -Depth 8 | Set-Content $jsonFile }

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')) { throw 'Run it elevated.' }
try { $fs = [IO.File]::Open($lock, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read) }
catch [IO.IOException] { throw "The lab lock is held: $(Get-Content $lock -Raw)" }
$bytes = [Text.Encoding]::UTF8.GetBytes("machine-vault | lab 064 $Phase | pid $PID | $((Get-Date).ToString('o'))")
$fs.Write($bytes, 0, $bytes.Length); $fs.Close()

Import-Module Hyper-V
Import-Module BitLocker -WarningAction SilentlyContinue
$password = -join ((48..57) + (65..90) + (97..122) | Get-Random -Count 24 | ForEach-Object { [char]$_ })
$secure = ConvertTo-SecureString $password -AsPlainText -Force
$vol = $null; $vmDir = $null; $cred = $null

function Get-VaultVolume { Get-DiskImage -ImagePath $vaultFile | Get-Disk | Get-Partition | Where-Object Type -eq 'Basic' | Get-Volume }
function Get-VaultPath { "$((Get-VaultVolume).Path)" }
function Open-Vault {
    Mount-VHD -Path $vaultFile -NoDriveLetter
    Unlock-BitLocker -MountPoint (Get-VaultPath) -Password $secure | Out-Null
    $part = Get-DiskImage -ImagePath $vaultFile | Get-Disk | Get-Partition | Where-Object Type -eq 'Basic'
    if (-not ($part.AccessPaths -contains "$mnt\")) { Add-PartitionAccessPath -InputObject $part -AccessPath "$mnt\" }
}
function Close-Vault {
    $v = Get-VaultPath
    Lock-BitLocker -MountPoint $v -ForceDismount | Out-Null
    Dismount-VHD -Path $vaultFile
}
function Wait-Guest([int]$Seconds = 300) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        if ((Get-VM $name).State -ne 'Running') { throw "The VM is $((Get-VM $name).State) while waiting for Windows." }
        try { $null = Invoke-Command -VMName $name -Credential $cred -ScriptBlock { 1 } -ErrorAction Stop; return [math]::Round($sw.Elapsed.TotalSeconds, 1) }
        catch { Start-Sleep -Seconds 2 }
    }
    throw "Windows didn't answer in $Seconds s."
}
function Guest([scriptblock]$Body, [object[]]$ArgumentList = @()) { Invoke-Command -VMName $name -Credential $cred -ScriptBlock $Body -ArgumentList $ArgumentList -ErrorAction Stop }
function Get-GuestFacts {
    Guest {
        [ordered]@{
            boot = [string](Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().ToString('o')
            gpu = @(Get-CimInstance Win32_VideoController | ForEach-Object { "$($_.Name) | $($_.Status) | $($_.ConfigManagerErrorCode)" })
        }
    }
}

try {
    New-Item -ItemType Directory -Force $mnt | Out-Null
    Step 'vault.create' {
        $null = New-VHD -Path $vaultFile -SizeBytes 80GB -Dynamic
        $disk = Mount-VHD -Path $vaultFile -NoDriveLetter -Passthru | Get-Disk
        Initialize-Disk -Number $disk.Number -PartitionStyle GPT
        $part = New-Partition -DiskNumber $disk.Number -UseMaximumSize
        $null = Format-Volume -Partition $part -FileSystem NTFS -NewFileSystemLabel 'GpuVM vault' -Confirm:$false
        Add-PartitionAccessPath -InputObject $part -AccessPath "$mnt\"
        (Get-VaultPath)
    }
    Step 'vault.encrypt' {
        $v = Get-VaultPath
        $null = Enable-BitLocker -MountPoint $v -EncryptionMethod XtsAes256 -UsedSpaceOnly -PasswordProtector -Password $secure
        $null = Add-BitLockerKeyProtector -MountPoint $v -RecoveryPasswordProtector
        $sw = [Diagnostics.Stopwatch]::StartNew()
        while ((Get-BitLockerVolume -MountPoint $v).VolumeStatus -ne 'FullyEncrypted') {
            if ($sw.Elapsed.TotalSeconds -gt 300) { throw 'Encryption did not finish in 5 min.' }
            Start-Sleep -Milliseconds 500
        }
        $b = Get-BitLockerVolume -MountPoint $v
        [ordered]@{ method = "$($b.EncryptionMethod)"; status = "$($b.VolumeStatus)"; protectors = @($b.KeyProtector.KeyProtectorType | ForEach-Object { "$_" }) }
    }
    Set-Content (Join-Path $mnt 'marker.txt') 'lab064 secret marker'
    Step 'vault.lock' { Close-Vault; [ordered]@{ markerVisible = (Test-Path (Join-Path $mnt 'marker.txt')) } }
    Step 'vault.attacker' {
        # Someone with admin rights and no password: mount the container and try to read it.
        $disk = Mount-VHD -Path $vaultFile -NoDriveLetter -ReadOnly -Passthru | Get-Disk
        $part = Get-Partition -DiskNumber $disk.Number | Where-Object Type -eq 'Basic'
        $b = Get-BitLockerVolume -MountPoint "$((Get-Volume -Partition $part).Path)"
        $read = try { Get-Content (Join-Path $mnt 'marker.txt') -ErrorAction Stop } catch { "denied: $($_.Exception.Message)" }
        $fsType = "$((Get-Volume -Partition $part).FileSystemType)"
        Dismount-VHD -Path $vaultFile
        [ordered]@{ lockStatus = "$($b.LockStatus)"; fileSystem = $fsType; read = "$read" }
    }
    Step 'vault.unlock' { Open-Vault; [ordered]@{ marker = (Get-Content (Join-Path $mnt 'marker.txt') -Raw).Trim() } }

    if ($Phase -eq 'Full') {
        $gpuvm = 'C:\Program Files\GpuVM\gpuvm\src\GpuVM\GpuVM.psd1'
        Import-Module $gpuvm -Force
        $mod = Get-Module GpuVM
        if (Get-VM -Name $name -ErrorAction SilentlyContinue) { throw "A VM named $name already exists." }
        Step 'vm.create' { New-GpuVM -Name $name -Template $Template -Confirm:$false | Out-Null; Set-VMMemory -VMName $name -StartupBytes 4GB; (Get-VM $name).Path }
        $state = & $mod { param($n) Get-GpuVMState -Name $n } $name
        $vmDir = $state['vmDir']
        $cred = & $mod { param($s) Get-GpuVMGuestCredential -State $s } $state
        if (-not $cred) { throw 'No guest credential in the copy.' }
        Step 'vm.dataDisks' {
            $plain = Join-Path $work 'plain-data.vhdx'
            $inVault = Join-Path $mnt 'vault-data.vhdx'
            $null = New-VHD -Path $plain -SizeBytes 8GB -Dynamic
            $null = New-VHD -Path $inVault -SizeBytes 9GB -Dynamic
            Add-VMHardDiskDrive -VMName $name -Path $plain
            Add-VMHardDiskDrive -VMName $name -Path $inVault
            @(Get-VMHardDiskDrive -VMName $name | ForEach-Object Path)
        }
        Step 'vm.firstStart' { Start-VM $name; Wait-Guest 600 }
        Step 'guest.facts.first' { Get-GuestFacts }
        Step 'guest.prepareDisks' {
            Guest {
                $raw = @(Get-Disk | Where-Object PartitionStyle -eq 'RAW' | Sort-Object Size)
                if ($raw.Count -ne 2) { throw "Expected 2 raw disks, found $($raw.Count)." }
                $letters = 'P', 'V'
                for ($i = 0; $i -lt 2; $i++) {
                    Initialize-Disk -Number $raw[$i].Number -PartitionStyle GPT
                    $null = New-Partition -DiskNumber $raw[$i].Number -UseMaximumSize -DriveLetter $letters[$i] | Format-Volume -FileSystem NTFS -Confirm:$false
                }
                'P=plain V=vault'
            }
        }
        $code = Get-Content (Join-Path $here 'bench.cs') -Raw
        for ($r = 1; $r -le $Rounds; $r++) {
            foreach ($arm in @(if ($r % 2) { 'P', 'V' } else { 'V', 'P' })) {
                Log "bench round $r arm $arm"
                $v = Guest { param($c, $d, $mb, $s) if (-not ('Lab064Bench' -as [type])) { Add-Type -TypeDefinition $c }; [Lab064Bench]::Run("${d}:\bench.bin", $mb, $s) } @($code, $arm, $BenchMB, $RandomSeconds)
                $row = [ordered]@{ round = $r; arm = $(if ($arm -eq 'P') { 'plain' } else { 'vault' }); seqWriteMBs = [math]::Round($v[0], 1); seqReadMBs = [math]::Round($v[1], 1)
                    randReadIops = [math]::Round($v[2]); randReadP50ms = [math]::Round($v[3], 3); randReadP99ms = [math]::Round($v[4], 3)
                    randWriteIops = [math]::Round($v[5]); randWriteP50ms = [math]::Round($v[6], 3); randWriteP99ms = [math]::Round($v[7], 3) }
                $result.bench += $row
                Log ($row | ConvertTo-Json -Compress)
                Save-Result
            }
        }
        Step 'vm.saveProbe' { try { Save-VM $name -ErrorAction Stop; 'saved (unexpected)' } catch { "refused: $($_.Exception.Message)" } }
        if ((Get-VM $name).State -ne 'Running') { Start-VM $name; $null = Wait-Guest 300 }
        Step 'guest.hibernate' {
            $facts = Get-GuestFacts
            $support = Guest { (powercfg /h on 2>&1 | Out-String).Trim(); (powercfg /a 2>&1 | Out-String).Trim() }
            Guest { Start-Process shutdown.exe -ArgumentList '/h' -WindowStyle Hidden }
            $sw = [Diagnostics.Stopwatch]::StartNew()
            while ((Get-VM $name).State -ne 'Off' -and $sw.Elapsed.TotalSeconds -lt 180) { Start-Sleep -Milliseconds 500 }
            $off = (Get-VM $name).State -eq 'Off'
            if (-not $off) { Stop-VM $name -Force:$false; }
            $script:bootBefore = $facts.boot
            [ordered]@{ hibernatedOff = $off; secondsToOff = [math]::Round($sw.Elapsed.TotalSeconds, 1); bootBefore = $facts.boot; powercfg = @($support) }
        }
        Step 'vm.moveIntoVault' {
            Get-VMHardDiskDrive -VMName $name | Where-Object Path -like "$work\plain-data.vhdx" | Remove-VMHardDiskDrive
            Move-VMStorage -VMName $name -DestinationStoragePath (Join-Path $mnt $name)
            [ordered]@{ path = (Get-VM $name).Path; disks = @(Get-VMHardDiskDrive -VMName $name | ForEach-Object Path) }
        }
        Step 'vm.lock' {
            Close-Vault
            $vm = Get-VM $name -ErrorAction SilentlyContinue
            $start = try { Start-VM $name -ErrorAction Stop; 'started (BAD)' } catch { "refused: $($_.Exception.Message)" }
            $mountDisk = try { Mount-VHD -Path (Join-Path $mnt "$name\x.vhdx") -ErrorAction Stop; 'mounted (BAD)' } catch { 'no disk file reachable' }
            [ordered]@{ vmListed = [bool]$vm; state = "$($vm.State)"; status = "$($vm.Status)"; start = $start; disk = $mountDisk }
        }
        Step 'vm.unlock' {
            Open-Vault
            $sw = [Diagnostics.Stopwatch]::StartNew()
            while ((Get-VM $name).Status -notmatch 'Operating normally' -and $sw.Elapsed.TotalSeconds -lt 60) { Start-Sleep -Milliseconds 500 }
            [ordered]@{ state = "$((Get-VM $name).State)"; status = "$((Get-VM $name).Status)"; secondsUntilNormal = [math]::Round($sw.Elapsed.TotalSeconds, 1) }
        }
        Step 'vm.resumeFromVault' { Start-VM $name; Wait-Guest 300 }
        Step 'guest.facts.resumed' { $f = Get-GuestFacts; $f.resumedSameBoot = ($f.boot -eq $script:bootBefore); $f }
        Step 'vm.restart' { Stop-VM $name; Start-VM $name; Wait-Guest 300 }
        Step 'guest.facts.cold' { Get-GuestFacts }
    }
}
catch {
    $result.errors += "$($_.Exception.Message) @ $($_.InvocationInfo.ScriptLineNumber)"
    Log "ERROR $($_.Exception.Message) @ line $($_.InvocationInfo.ScriptLineNumber)"
}
finally {
    Log 'cleanup'
    try {
        if (Get-VM -Name $name -ErrorAction SilentlyContinue) {
            if (-not (Test-Path $mnt\$name) -and (Test-Path $vaultFile)) { try { Open-Vault } catch { } }
            Stop-VM -Name $name -TurnOff -Force -ErrorAction SilentlyContinue
            Remove-VM -Name $name -Force
        }
    } catch { $result.errors += "cleanup vm: $($_.Exception.Message)" }
    try { if ((Get-DiskImage -ImagePath $vaultFile -ErrorAction SilentlyContinue).Attached) { Dismount-VHD -Path $vaultFile } } catch { $result.errors += "cleanup vault: $($_.Exception.Message)" }
    if ($vmDir -and (Split-Path $vmDir -Leaf) -eq $name -and (Test-Path $vmDir)) { Remove-Item -Recurse -Force $vmDir }
    if (Test-Path $work) { Remove-Item -Recurse -Force $work }
    Save-Result
    Remove-Item $lock -Force -ErrorAction SilentlyContinue
    Log "done; left behind: vm=$([bool](Get-VM -Name $name -ErrorAction SilentlyContinue)) work=$(Test-Path $work) lock=$(Test-Path $lock)"
}
