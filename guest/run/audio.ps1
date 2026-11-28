# The machine's audio, with guest\streaming.ps1 (its text in $code). repair: 'ok', 'install' or 'error: ...';
# install: from an admin-only folder holding the installer and the audio server's source; sink: the speaker's name.
param($step, $code, $hash, $dir)
switch ($step) {
    'repair' {
        . ([scriptblock]::Create($code))
        Repair-GpuVMAudio -SourceHash $hash
    }
    'install' {
        . ([scriptblock]::Create($code))
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $dir 'audio\UsbAudioServer.cs')).Hash -ne $hash) { return 'error: the audio server''s source isn''t the one sent' }
        Install-GpuVMAudio -Dir (Join-Path $dir 'streaming') -Root $dir
    }
    'sink' {
        # Windows localizes the speaker's name: found as a render endpoint ({0.0.0.…}) of the device GpuVM names.
        Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue |
            Where-Object { $_.InstanceId -like 'SWD\MMDEVAPI\{0.0.0.*' -and $_.FriendlyName -like '*GpuVM Audio*' -and $_.Status -eq 'OK' } |
            Select-Object -First 1 -ExpandProperty FriendlyName
    }
}
