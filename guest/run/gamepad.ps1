# Controller support (ViGEmBus). Without $path: whether it is there. With it: the installer, checked and run from an
# admin-only folder (in C:\GpuVM a guest user could swap it between check and run).
param($path, $hash)
if (-not $path) { return [bool](Get-CimInstance Win32_SystemDriver -Filter "Name='ViGEmBus'" -ErrorAction SilentlyContinue) }
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash -ne $hash) { return 'error: the installer isn''t the expected one' }
$signature = Get-AuthenticodeSignature -LiteralPath $path
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '^CN=Nefarius Software Solutions e\.U\.,') {
    return 'error: the installer doesn''t have its author''s signature'
}
$p = Start-Process $path -ArgumentList '/quiet', '/norestart' -Wait -PassThru
if ($p.ExitCode -notin 0, 3010) { return "error: the installer ended with code $($p.ExitCode)" }
if (-not (Get-CimInstance Win32_SystemDriver -Filter "Name='ViGEmBus'")) { return 'error: the driver didn''t get installed' }
'ok'
