<#
.SYNOPSIS
Start one timed AirDrop session on a dedicated MT7925 while RustyFiles is the shell.
.DESCRIPTION
Use the independent mt7925_bringup driver and the matching winawdl tools.
Bundle must contain winawdl_mt7925.exe, awdld.exe, Wintun and the two firmware
files listed below. Supply trusted SHA-256 values for the two executables and
the installed driver, the local two-letter country code and the full path of
the unelevated rustyfiles.exe that will send or receive files.

Run with -Check first. Only the live bridge needs elevation. This script
does not install, switch or restart drivers. The r36 driver requires a fresh
device start between sessions. Check stopped.ok in the last session directory
under Program Files before restarting the dedicated device.

To end early, create an empty file named stop in Bundle. Remove it after
shutdown before the next session. Leave the controller open during cleanup.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Bundle,
    [Parameter(Mandatory)][string] $RustyFiles,
    [Parameter(Mandatory)][ValidatePattern('^[a-fA-F0-9]{64}$')][string] $RadioHash,
    [Parameter(Mandatory)][ValidatePattern('^[a-fA-F0-9]{64}$')][string] $DaemonHash,
    [Parameter(Mandatory)][ValidatePattern('^[a-fA-F0-9]{64}$')][string] $DriverHash,
    [Parameter(Mandatory)][ValidatePattern('^[A-Z]{2}$')][string] $Country,
    [ValidateRange(60,600)][int] $Seconds = 300,
    [switch] $Check
)

$ErrorActionPreference = 'Stop'
$session = (Get-Process -Id $PID).SessionId
$files = @{
    'winawdl_mt7925.exe' = $RadioHash
    'awdld.exe' = $DaemonHash
    'wintun.dll' = 'e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce'
    'WIFI_MT7925_PATCH_MCU_1_1_hdr.bin' = '8eb46014d2a6b4124472eee7476d995008a6f40b1daffef87eb42f30d98699e1'
    'WIFI_RAM_CODE_MT7925_1_1.bin' = '23ff53b4bb639b30481e2e06bb1688569ad1ba971b897936db539882abfbd120'
}
function Assert-Digest($Path, $Hash) {
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Hash) {
        throw "Unexpected SHA-256 for $Path"
    }
}
function Assert-Bundle($Folder) {
    foreach ($name in $files.Keys) { Assert-Digest (Join-Path $Folder $name) $files[$name] }
    if ((Get-AuthenticodeSignature -LiteralPath (Join-Path $Folder 'wintun.dll')).Status -ne 'Valid') {
        throw 'Wintun signature check failed.'
    }
}
function Get-ShellGuard {
    $shells = @(Get-CimInstance Win32_Process -Filter "Name='rustyfiles.exe' AND SessionId=$session" |
        Where-Object { $_.CommandLine -match '\s--shell\s+--mode\s+shell(\s|$)' })
    if ($shells.Count -ne 1) { throw 'Start RustyFiles as the replacement shell first.' }
    $shell = $shells[0]
    $guard = Get-Process -Id $shell.ParentProcessId
    if ($guard.SessionId -ne $session -or $guard.StartTime -gt $shell.CreationDate -or
        $guard.Path -ne (Join-Path (Split-Path $shell.ExecutablePath) 'rustyfiles-shellguard.exe')) {
        throw 'Missing RustyFiles shell supervisor.'
    }
    $ready = [Threading.EventWaitHandle]::OpenExisting("Local\rustyfiles-shell-ready-$($guard.Id)")
    try {
        if (!$ready.WaitOne(0)) { throw 'RustyFiles shell is not ready.' }
    } finally { $ready.Dispose() }
    # The escape event's lifetime tells RustyFiles if the guard is alive.
    # Holding it open here would prevent recovery after a shell update.
    $hostProcess = Get-Process -Id $shell.ProcessId
    $null = $guard.Handle
    $null = $hostProcess.Handle
    return [pscustomobject]@{ Guard = $guard; Shell = $hostProcess }
}
function Get-Radio {
    $cards = @(Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'PCI\VEN_14C3&DEV_7925&SUBSYS_60001A3B&REV_00\*' })
    if ($cards.Count -ne 1 -or $cards[0].Status -ne 'OK' -or $cards[0].Class -ne 'System' -or
        (Get-PnpDeviceProperty -InstanceId $cards[0].InstanceId -KeyName DEVPKEY_Device_Service).Data -ne 'mt7925_bringup') {
        throw 'A dedicated MT7925 with a running mt7925_bringup driver is required.'
    }
    $driver = Get-CimInstance Win32_SystemDriver -Filter "Name='mt7925_bringup'"
    if (!$driver.Started) { throw 'Radio driver is not running.' }
    Assert-Digest $driver.PathName $DriverHash
    return $cards[0]
}
function Assert-Free {
    if ((Get-Process -Name winawdl_mt7925,awdld -ErrorAction SilentlyContinue) -or
        (Get-NetAdapter -Name awdl0 -IncludeHidden -ErrorAction SilentlyContinue)) {
        throw 'An existing AWDL session already owns the radio or adapter.'
    }
}
function Get-Link {
    $link = Get-NetAdapter -Name awdl0 -IncludeHidden -ErrorAction SilentlyContinue
    if (!$link -or $link.Status -ne 'Up' -or [guid]$link.InterfaceGuid -ne [guid]'2be941ea-a750-450a-ba41-fdd8df0870b6') { return }
    $ips = @(Get-NetIPAddress -InterfaceIndex $link.ifIndex -AddressFamily IPv6 -AddressState Preferred -ErrorAction SilentlyContinue |
        Where-Object { !$_.SkipAsSource -and $_.PrefixLength -eq 64 })
    if ($ips.Count -ne 1) { return }
    $ip = [ipaddress]$ips[0].IPAddress
    $bytes = $ip.GetAddressBytes()
    if ($ip.IsIPv6LinkLocal -and $bytes[11] -eq 255 -and $bytes[12] -eq 254) { return $link }
}

$Bundle = (Get-Item -LiteralPath $Bundle).FullName
$RustyFiles = (Get-Item -LiteralPath $RustyFiles).FullName
if ($RustyFiles -notmatch '^[A-Z]:\\.*\\rustyfiles\.exe$' -or $Bundle -notmatch '^[A-Z]:\\') { throw 'Use local paths.' }
Assert-Bundle $Bundle
$desktop = Get-ShellGuard
$card = Get-Radio
Assert-Free
$cancel = Join-Path $Bundle 'stop'
if (Test-Path -LiteralPath $cancel) { throw 'A stop request is pending.' }
if ($Check) { Write-Output 'Bridge preflight passed. No radio commands sent.'; return }
if (!([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'The Wintun adapter needs an administrator. Run only the bridge elevated.'
}

# Use an administrator-owned, fresh directory for the elevated tools and
# their DLL. Never execute from the caller's writable build directory.
$tag = 'RustyFiles-AWDL-' + [guid]::NewGuid().ToString('N')
$dir = (New-Item -ItemType Directory -Path (Join-Path ([Environment]::GetFolderPath('ProgramFiles')) $tag)).FullName
$stop = Join-Path $dir 'stop'
$radio = $daemon = $null
$readyForUse = $false
$rules = @()
$clock = [Diagnostics.Stopwatch]::StartNew()
function Write-State($Text) {
    # A status reader on Windows can briefly hold a non-sharing handle.
    for ($attempt = 0; $attempt -lt 5; $attempt++) {
        try {
            Add-Content -LiteralPath "$dir\session.log" -Encoding UTF8 -Value "$(Get-Date -Format o) $Text"
            return
        } catch [IO.IOException] { Start-Sleep -Milliseconds 100 }
    }
    Write-Warning $Text
}
function Test-End {
    return $desktop.Guard.HasExited -or $desktop.Shell.HasExited -or (Test-Path -LiteralPath $cancel) -or $clock.Elapsed.TotalSeconds -ge $Seconds
}
function Wait-Ready($Process, $Limit, $Condition) {
    $deadline = $clock.Elapsed.TotalSeconds + $Limit
    do {
        if ($radio.HasExited -or $Process.HasExited) { throw 'A bridge component exited during startup.' }
        if (Test-End) { throw 'Stopped during startup.' }
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 300
    } while ($clock.Elapsed.TotalSeconds -lt $deadline)
    throw 'The radio or link did not become ready in time.'
}
function Close-Bridge {
    # A failed stop request must not prevent removal of either firewall rule.
    $failures = @()
    try {
        if ($radio -and !$radio.HasExited) { Set-Content -LiteralPath $stop -Encoding ASCII -Value '' -ErrorAction Stop }
    } catch { $failures += "Stop request failed: $_" }
    foreach ($name in $rules) {
        try { Remove-NetFirewallRule -Name $name -ErrorAction Stop }
        catch { $failures += "Could not remove rule $name. $_" }
    }
    foreach ($child in @($radio,$daemon)) {
        if (!$child) { continue }
        try {
            if (!$child.WaitForExit(25000)) { $failures += "Process $($child.Id) did not exit." }
            elseif ($child.ExitCode -ne 0) { $failures += "Process $($child.Id) did not report a successful exit." }
        } catch { $failures += "Process wait failed: $_" }
    }
    if ($radio) {
        # stderr also reports these flags on an unsuccessful STOP.
        try {
            if (!(Select-String -LiteralPath "$dir\radio.log" -Pattern '^Radio STOP confirmed: stopped=1 quiescent=1 ready=0\.$' -Quiet)) {
                $failures += 'Radio STOP was not confirmed.'
            }
        } catch { $failures += "Could not read the radio response: $_" }
    }
    if ($daemon) {
        try {
            # A named lookup cannot distinguish a missing adapter from a failed query.
            for ($attempt = 0; $attempt -lt 20; $attempt++) {
                $adapter = Get-NetAdapter -IncludeHidden -ErrorAction Stop | Where-Object {
                    $_.Name -eq 'awdl0' -or ([string]$_.InterfaceGuid).Trim('{}') -eq '2be941ea-a750-450a-ba41-fdd8df0870b6'
                }
                if (!$adapter) { break }
                Start-Sleep -Milliseconds 250
            }
            if ($adapter) { $failures += 'AWDL adapter still present.' }
        } catch { $failures += "Could not verify adapter removal: $_" }
    }
    foreach ($name in $files.Keys) {
        try {
            $path = Join-Path $dir $name
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -ErrorAction Stop }
        } catch { $failures += "Could not remove $name. $_" }
    }
    if ($failures.Count) { throw ($failures -join ' ') }
    if ($readyForUse -and $radio -and $daemon) {
        Write-State 'Radio stopped and quiescent. Session ended.'
        # Publish both identifiers together, so a partial write cannot signal success.
        Set-Content -LiteralPath "$dir\stopped.tmp" -Encoding ASCII -Value @($card.InstanceId,$DriverHash) -ErrorAction Stop
        Rename-Item -LiteralPath "$dir\stopped.tmp" -NewName 'stopped.ok' -ErrorAction Stop
    }
}
try {
    Write-State 'Preparing verified radio tools'
    foreach ($name in $files.Keys) { Copy-Item -LiteralPath (Join-Path $Bundle $name) -Destination $dir }
    Assert-Bundle $dir
    Assert-Free
    if ((Get-ShellGuard).Guard.Id -ne $desktop.Guard.Id -or (Test-End)) { throw 'The shell session changed.' }
    $options = @{ WorkingDirectory=$dir; WindowStyle='Hidden'; PassThru=$true }
    $argsRadio = @('--run','--firmware',('"' + $dir + '"'),'--country',$Country.ToUpperInvariant(),
        '--channel','6','--power-half-dbm','20','--fixed-channel','--seconds',$Seconds,'--stop-file',('"' + $stop + '"'))
    $radio = Start-Process @options -FilePath "$dir\winawdl_mt7925.exe" -ArgumentList $argsRadio -RedirectStandardOutput "$dir\radio.log" -RedirectStandardError "$dir\radio.err"
    # Windows PowerShell 5.1 loses redirected processes' exit codes without a cached handle.
    $null = $radio.Handle
    Wait-Ready $radio 65 { Select-String -LiteralPath "$dir\radio.log" -SimpleMatch 'Local radio initialized' -Quiet }
    Write-State 'Firmware ready'
    $daemon = Start-Process @options -FilePath "$dir\awdld.exe" -ArgumentList '-c 6 -r -t 54' -RedirectStandardOutput "$dir\daemon.log" -RedirectStandardError "$dir\daemon.err"
    $null = $daemon.Handle
    Wait-Ready $daemon 35 { Get-Link }
    $link = Get-Link
    if (!$link) { throw 'AWDL link lost before firewall setup.' }
    foreach ($pair in @(@('UDP',5353),@('TCP',8770))) {
        $name = "$tag-$($pair[0])"
        $rules += $name
        New-NetFirewallRule -Name $name -DisplayName $name -Direction Inbound -Action Allow -InterfaceAlias awdl0 -Program $RustyFiles -Protocol $pair[0] -LocalPort $pair[1] -RemoteAddress 'fe80::/64' | Out-Null
    }
    Write-State "Ready on awdl0, index $($link.ifIndex)"
    while (!(Test-End)) {
        if ($radio.HasExited -or $daemon.HasExited) { throw 'Bridge component stopped.' }
        Start-Sleep -Milliseconds 700
    }
    $readyForUse = $true
} catch {
    Write-State $_.Exception.Message
    throw
} finally {
    try { Close-Bridge }
    catch {
        Write-State "Shutdown failed: $_"
        if ($readyForUse) { throw }
        Write-Warning "Shutdown failed: $_"
    }
}
