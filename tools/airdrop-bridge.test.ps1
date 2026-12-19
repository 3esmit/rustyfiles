# Load only the cleanup function. The bridge's top-level code must never run in a test.
$ErrorActionPreference = 'Stop'
$parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    "$PSScriptRoot\airdrop-bridge.ps1", [ref]$null, [ref]$parseErrors)
if ($parseErrors) { throw ($parseErrors -join [Environment]::NewLine) }
$node = $ast.Find({
    param($item)
    $item -is [Management.Automation.Language.FunctionDefinitionAst] -and $item.Name -eq 'Close-Bridge'
}, $false)
if (!$node) { throw 'Missing Close-Bridge' }
. ([scriptblock]::Create($node.Extent.Text))

function New-FakeChild($Name) {
    $child = [pscustomobject]@{ Name=$Name; HasExited=$false; ExitCode=0; Waited=$false }
    $child | Add-Member ScriptMethod WaitForExit {
        param($timeout)
        $this.Waited = $true
        $this.HasExited = $scenario -ne "$($this.Name)-timeout"
        return $this.HasExited
    }
    return $child
}
function Set-Content($LiteralPath, $Value, $Encoding) {
    if ($LiteralPath -eq $stop) {
        $seen.Stop = $true
        if ($scenario -eq 'stop') { throw 'Cannot signal stop' }
    } elseif ($LiteralPath -eq "$dir\stopped.tmp") {
        if ($scenario -eq 'marker') { throw 'Cannot write marker' }
        if ($Value.Count -ne 2 -or $Value[0] -ne $card.InstanceId -or $Value[1] -ne $DriverHash) {
            throw 'Marker does not identify this device and driver'
        }
        $seen.Prepared = $true
    } else { throw "Unexpected write to $LiteralPath" }
}
function Rename-Item($LiteralPath, $NewName) {
    if (!$seen.Prepared -or $LiteralPath -ne "$dir\stopped.tmp" -or $NewName -ne 'stopped.ok') { throw 'Wrong marker' }
    $seen.Marker = $true
}
function Remove-NetFirewallRule($Name) {
    $seen.Rules += $Name
    if ($scenario -eq 'firewall' -and $Name -eq 'udp') { throw 'Cannot remove first rule' }
}
function Get-NetAdapter([switch]$IncludeHidden) {
    if ($scenario -eq 'adapter') {
        [pscustomobject]@{ Name='awdl0'; InterfaceGuid='2be941ea-a750-450a-ba41-fdd8df0870b6' }
    }
}
function Select-String($LiteralPath, $Pattern, [switch]$Quiet) {
    $line = 'Radio STOP confirmed: stopped=1 quiescent=1 ready=0.'
    if ($scenario -eq 'unconfirmed') { $line = 'Radio STOP reply: result=1 error=0 stop_error=1 stopped=1 quiescent=1 ready=0' }
    return $LiteralPath -eq "$dir\radio.log" -and $line -match $Pattern
}
function Start-Sleep {}
function Write-State {}
function Test-Path { return $true }
function Remove-Item($LiteralPath) {
    if ($scenario -eq 'file') { throw 'Cannot remove tool' }
    $seen.Removed = $LiteralPath
}

$dir = "$PSScriptRoot\mock-session"
$stop = "$dir\stop"
$rules = @('udp','tcp')
$files = @{ 'radio.exe'='mock' }
$card = [pscustomobject]@{ InstanceId='mock-device' }
$DriverHash = 'a' * 64
foreach ($scenario in 'ok','startup','stop','firewall','radio-timeout','daemon-timeout','exit','unknown-exit','adapter','unconfirmed','file','marker') {
    $readyForUse = $scenario -ne 'startup'
    $seen = @{ Stop=$false; Rules=@(); Marker=$false }
    $radio = New-FakeChild 'radio'
    $daemon = New-FakeChild 'daemon'
    if ($scenario -eq 'exit') { $daemon.ExitCode = 1 }
    if ($scenario -eq 'unknown-exit') { $radio.ExitCode = $null }
    $failure = $null
    try { Close-Bridge } catch { $failure = $_ }
    if (!$seen.Stop -or ($seen.Rules -join ',') -ne 'udp,tcp' -or !$radio.Waited -or !$daemon.Waited) {
        throw "Cleanup skipped a required step in $scenario. $failure"
    }
    if ($scenario -in 'ok','startup') {
        if ($failure -or $seen.Marker -ne $readyForUse -or $seen.Removed -ne "$dir\radio.exe") {
            throw "Expected verified cleanup in $scenario. $failure"
        }
    } elseif (!$failure -or $seen.Marker) {
        throw "Cleanup did not reject $scenario safely."
    }
}
Write-Output 'Bridge cleanup tests passed.'
