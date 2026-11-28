# Work a machine gets when it is opened. protect: C:\GpuVM restricted to administrators, all the way down ($arg is
# guest\run\folders.ps1); expand: C: grown to its disk (the new size in GB, 0 when nothing changed); rename: the
# computer's name ($arg), with the automatic sign-in's domain.
param($step, $arg)
switch ($step) {
    'protect' {
        . ([scriptblock]::Create($arg))
        Protect-GpuVMGuestRoot -Path (Join-Path $env:SystemDrive 'GpuVM') -Deep
    }
    'expand' {
        $partition = Get-Partition -DriveLetter C
        $max = (Get-PartitionSupportedSize -DriveLetter C).SizeMax
        if ($max - $partition.Size -lt 1GB) { return 0 }
        Resize-Partition -DriveLetter C -Size $max
        [math]::Round($max / 1GB)
    }
    'rename' {
        if ($env:COMPUTERNAME -ne $arg) {
            Rename-Computer -NewName $arg -Force -WarningAction SilentlyContinue
            # Automatic sign-in uses the computer name as the account's domain; with the old one it would fail.
            Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name DefaultDomainName -Value $arg
        }
    }
}
