# Whether someone is signed in on the screen with a desktop: 'ready', 'updating' (Windows installs updates) or 'signing-in'.
$user = (Get-CimInstance Win32_ComputerSystem).UserName
$desktop = [bool](Get-Process explorer -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -gt 0 })
# TiWorker is Windows' update installer at work.
$updating = [bool](Get-Process TiWorker -ErrorAction SilentlyContinue)
if ($user -and $desktop) { 'ready' } elseif ($updating) { 'updating' } else { 'signing-in' }
