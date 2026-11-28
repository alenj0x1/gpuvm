# What a copy from this machine to another one takes: the chosen files and folders, everything under the folders,
# links skipped (counted).
param([string[]]$paths)
$out = [System.Collections.Generic.List[object]]::new()
$skipped = 0
foreach ($p in $paths) {
    $item = Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
    if (-not $item -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $skipped++; continue }
    if (-not $item.PSIsContainer) { $out.Add([ordered]@{ rel = $item.Name; full = $item.FullName; size = $item.Length; dir = $false }); continue }
    $out.Add([ordered]@{ rel = $item.Name; full = $item.FullName; size = 0; dir = $true })
    $pending = [System.Collections.Generic.Stack[object]]::new()
    $pending.Push(@($item.FullName, $item.Name))
    while ($pending.Count) {
        $dir, $rel = $pending.Pop()
        foreach ($child in [IO.DirectoryInfo]::new($dir).GetFileSystemInfos()) {
            if ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) { $skipped++; continue }
            $isDir = $child -is [IO.DirectoryInfo]
            $out.Add([ordered]@{ rel = "$rel\$($child.Name)"; full = $child.FullName; size = $(if ($isDir) { 0 } else { $child.Length }); dir = $isDir })
            if ($isDir) { $pending.Push(@($child.FullName, "$rel\$($child.Name)")) }
        }
    }
}
[ordered]@{ entries = $out.ToArray(); skipped = $skipped }
