# One catalog app: downloaded from its publisher, checked (pinned hash and/or Authenticode signer) and installed.
param($entry, $runAsUser)
$ErrorActionPreference = 'Stop'
$expand = { param($path) [regex]::Replace($path, '\$\{([^}]+)\}', { param($m) [Environment]::GetEnvironmentVariable($m.Groups[1].Value) }) }
$places = @($entry['installed'] | ForEach-Object { & $expand $_ })
$isInstalled = { [bool]($places | Where-Object { Test-Path -LiteralPath $_ }) }
if (& $isInstalled) { return @{ status = 'present' } }
$dir = Join-Path $env:TEMP 'GpuVM-apps'
New-Item -ItemType Directory -Force $dir | Out-Null
$file = Join-Path $dir $entry['file']
Invoke-WebRequest -Uri $entry['url'] -OutFile $file -UseBasicParsing
# Kept open (others can only read it) from the checks until the installer has run, so it can't be swapped.
$lock = [IO.File]::Open($file, 'Open', 'Read', 'Read')
try {
    if ($entry['sha256'] -and (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $entry['sha256']) {
        return @{ status = 'unsigned'; detail = 'the file doesn''t match the verified version' }
    }
    # Without a signer (the publisher does not sign, as 7-Zip) the pinned hash above is the only check.
    if ($entry['signer']) {
        $signature = Get-AuthenticodeSignature -LiteralPath $file
        $subject = if ($signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { '' }
        # The organization (O=) must be exactly the publisher's legal name, not just start with it.
        $signer = [regex]::Escape($entry['signer'])
        if ($signature.Status -ne 'Valid' -or $subject -notmatch "(^|,\s*)O=`"?$signer`"?(,|$)") {
            return @{ status = 'unsigned'; detail = "$($signature.Status) $subject" }
        }
    }
    if ($entry['asUser']) {
        $run = & ([scriptblock]::Create($runAsUser)) $file @($entry['args'])
        if ($run['error']) { return @{ status = 'failed'; detail = $run['error'] } }
        $finished = $run['finished']
        $exitCode = $run['code']
    }
    else {
        $process = if ($file.EndsWith('.msi')) {
            Start-Process msiexec.exe -ArgumentList (@('/i', "`"$file`"") + $entry['args']) -PassThru
        }
        else { Start-Process -FilePath $file -ArgumentList $entry['args'] -PassThru }
        # Only the installer itself: -Wait would also wait for what it leaves running (Discord, Chrome's updater).
        $finished = $process.WaitForExit(600000)
        $exitCode = $process.ExitCode
    }
    if (-not $finished) { return @{ status = 'failed'; detail = 'the installer didn''t finish in 10 minutes' } }
    for ($i = 0; $i -lt 60 -and -not (& $isInstalled); $i++) { Start-Sleep -Seconds 2 }
    @{ status = if (& $isInstalled) { 'installed' } else { 'failed' }; detail = "code $exitCode" }
}
finally {
    $lock.Dispose()
    Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
}
