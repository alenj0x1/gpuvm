$script:AdminPromptDir = 'C:\Program Files\GpuVM\AdminPrompt'

function Install-GuestAdminPrompt {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][pscredential]$Credential
    )
    $source = Get-RepoPath 'guest\admin-prompt.ps1'
    $code = Get-Content -Raw -LiteralPath $source
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $source).Hash
    $answer = Invoke-Guest -Name $Name -Credential $Credential -ArgumentList $code, $hash, $script:AdminPromptDir -ScriptBlock {
        param($code, $hash, $dir)
        $file = Join-Path $dir 'admin-prompt.ps1'
        $task = Get-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -ErrorAction SilentlyContinue
        if ((Test-Path $file) -and (Get-FileHash -Algorithm SHA256 $file).Hash -eq $hash -and $task) {
            if ($task.State -ne 'Running') { Start-ScheduledTask -TaskName 'GpuVM-AdminPrompt' }
            return 'unchanged'
        }
        # Under Program Files: only administrators can change what runs as SYSTEM.
        New-Item -ItemType Directory -Force $dir | Out-Null
        [IO.File]::WriteAllText($file, $code, [Text.UTF8Encoding]::new($true))
        $exe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $action = New-ScheduledTaskAction -Execute $exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$file`" -Mode watch"
        $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
        if ($task) { Stop-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -ErrorAction SilentlyContinue }
        Register-ScheduledTask -TaskName 'GpuVM-AdminPrompt' -Action $action -Trigger (New-ScheduledTaskTrigger -AtStartup) `
            -User SYSTEM -RunLevel Highest -Settings $settings -Force | Out-Null
        Start-ScheduledTask -TaskName 'GpuVM-AdminPrompt'
        'installed'
    }
    (ConvertTo-GuestString (@($answer)[-1])) -eq 'installed'
}

# Guest-controlled: callers rebuild what they use from short, checked strings.
function Get-GuestKvpJson {
    param([Parameter(Mandatory)]$VM, [Parameter(Mandatory)][string]$Key)
    # The agent reads the guest's GpuVM registry items (what Hyper-V's data exchange carried before).
    $text = try { [string](Invoke-GpuVMHcsAgent -Name $VM.Name -Method 'sys.kvp' -Params @{ op = 'get'; key = $Key } -TimeoutSec 5).Result['value'] } catch { '' }
    if (-not $text -or $text.Length -gt 2048) { return $null }
    $(try { $text | ConvertFrom-Json } catch { $null })
}

function Get-GuestAdminPromptState {
    param([Parameter(Mandatory)][string]$Name)
    $vm = Get-VM -Name $Name -ErrorAction Stop
    if ($vm.State -ne 'Running') { return $null }
    $data = Get-GuestKvpJson -VM $vm -Key 'GpuVMAdminPrompt'
    if ($data -isnot [pscustomobject]) { return $null }
    $field = @{}
    foreach ($p in $data.PSObject.Properties) { $field[$p.Name] = $p.Value }
    if ($field['open'] -ne $true) { return $null }
    $id = 0
    if (-not [int]::TryParse([string]$field['id'], [ref]$id) -or $id -le 0) { return $null }
    [pscustomobject]@{
        id        = $id
        app       = ConvertTo-GuestString $field['app'] -MaxLength 80
        publisher = ConvertTo-GuestString $field['publisher'] -MaxLength 80
        reading   = $field['reading'] -eq $true
        nonce     = if ([string]$field['nonce'] -cmatch '^[0-9a-f]{32}$') { [string]$field['nonce'] } else { $null }
    }
}

function Get-GuestAdminPrompt {
    param([Parameter(Mandatory)][string]$Name)
    $state = Get-GuestAdminPromptState -Name $Name
    if (-not $state) { return $null }
    [pscustomobject]@{ id = $state.id; app = $state.app; publisher = $state.publisher; reading = $state.reading }
}

# Host items appear in the guest under HKLM\SOFTWARE\Microsoft\Virtual Machine\External (the agent writes them there,
# where only SYSTEM and administrators can).
function Invoke-HostKvpMethod {
    param([Parameter(Mandatory)]$VM, [Parameter(Mandatory)][ValidateSet('AddKvpItems', 'ModifyKvpItems', 'RemoveKvpItems')][string]$Method,
        [Parameter(Mandatory)][string]$Key, [AllowEmptyString()][string]$Value = '')
    $op = if ($Method -eq 'RemoveKvpItems') { 'remove' } else { 'set' }
    $null = Invoke-GpuVMHcsAgent -Name $VM.Name -Method 'sys.kvp' -Params @{ op = $op; key = $Key; value = $Value } -TimeoutSec 10
}

function Set-HostKvpItem {
    param([Parameter(Mandatory)]$VM, [Parameter(Mandatory)][string]$Key, [Parameter(Mandatory)][string]$Value)
    try { Invoke-HostKvpMethod -VM $VM -Method ModifyKvpItems -Key $Key -Value $Value }
    catch { Invoke-HostKvpMethod -VM $VM -Method AddKvpItems -Key $Key -Value $Value }
}

function Send-GuestAdminPromptAnswer {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][ValidateSet('yes', 'no')][string]$Answer,
        [Parameter(Mandatory)][int]$PromptId,
        [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{32}$')][string]$Nonce,
        [int]$TimeoutMs = 6000
    )
    $vm = Get-VM -Name $Name -ErrorAction Stop
    $value = [ordered]@{ id = $PromptId; nonce = $Nonce; answer = $Answer } | ConvertTo-Json -Compress
    Set-HostKvpItem -VM $vm -Key 'GpuVMAdminPromptAnswer' -Value $value
    try {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while ($watch.ElapsedMilliseconds -lt $TimeoutMs) {
            $ack = Get-GuestKvpJson -VM $vm -Key 'GpuVMAdminPromptAnswered'
            if ($ack -is [pscustomobject] -and $ack.PSObject.Properties['nonce'] -and $ack.PSObject.Properties['result'] -and [string]$ack.nonce -ceq $Nonce) {
                return ConvertTo-GuestString $ack.result -MaxLength 120
            }
            Start-Sleep -Milliseconds 50
        }
        $null
    }
    finally {
        # Used once: removed so nothing is left for the guest to read again.
        try { Invoke-HostKvpMethod -VM $vm -Method RemoveKvpItems -Key 'GpuVMAdminPromptAnswer' } catch { }
    }
}

# Runs as SYSTEM in the guest: reaching the secure desktop needs it.
function Invoke-GuestAdminPromptAnswer {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][pscredential]$Credential,
        [Parameter(Mandatory)][ValidateSet('yes', 'no')][string]$Answer,
        [Parameter(Mandatory)][int]$PromptId
    )
    # $reply, not $answer: PowerShell ignores case and $Answer is the validated parameter.
    $reply = Invoke-Guest -Name $Name -Credential $Credential -ArgumentList $Answer, $PromptId, $script:AdminPromptDir -ScriptBlock {
        param($answer, $promptId, $dir)
        $file = Join-Path $dir 'admin-prompt.ps1'
        if (-not (Test-Path $file)) { return 'error: it isn''t installed' }
        $out = Join-Path $dir 'answer.txt'
        Remove-Item $out -ErrorAction SilentlyContinue
        $exe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $action = New-ScheduledTaskAction -Execute $exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -Command `"& '$file' -Mode answer -Action $answer -PromptId $promptId | Set-Content '$out'`""
        Register-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer' -Action $action -User SYSTEM -RunLevel Highest -Force | Out-Null
        try {
            Start-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer'
            for ($i = 0; $i -lt 60 -and -not (Test-Path $out); $i++) { Start-Sleep -Milliseconds 250 }
            if (Test-Path $out) { (Get-Content $out -Raw).Trim() } else { 'error: no answer' }
        }
        finally { Unregister-ScheduledTask -TaskName 'GpuVM-AdminPromptAnswer' -Confirm:$false -ErrorAction SilentlyContinue }
    }
    ConvertTo-GuestString (@($reply)[-1]) -MaxLength 120
}
