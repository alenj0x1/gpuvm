# A big file of a copy, made at its full size in the receiver's admin-only folder; its pieces are written into it.
param($p, [int64]$len)
New-Item -ItemType Directory -Force -Path (Split-Path $p) | Out-Null
$s = [IO.File]::Create($p); $s.SetLength($len); $s.Dispose()
