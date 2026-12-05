<#
Check fast-shell.ps1 of an extracted portable package (used by the release workflow).

    powershell -NoProfile -ExecutionPolicy Bypass -Command ". '.\dist\test\smoke.ps1' '<extracted-dir>'"

Dot-source this script (as above) so that fast-shell.ps1 runs in the global
scope, as it does when a user dot-sources it from the prompt.
#>
param([Parameter(Mandatory = $true)][string] $Root)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath $Root).Path
$bin = Join-Path $Root 'bin'
Write-Host "PowerShell $($PSVersionTable.PSVersion) ($($PSVersionTable.PSEdition))"

function Fail([string] $Message) { throw "smoke.ps1: $Message" }

$names = @(Get-ChildItem -LiteralPath $bin -File | ForEach-Object {
        if ($_.Extension -eq '.exe') { $_.BaseName } else { $_.Name }
    })
$beforePath = $env:PATH
$beforeAliases = @{}
foreach ($n in $names) {
    $a = Get-Alias -Name $n -Scope Global -ErrorAction SilentlyContinue
    if ($a) { $beforeAliases[$n] = "$($a.Definition)|$($a.Options)" }
}
Write-Host "colliding aliases: $($beforeAliases.Keys -join ', ')"
function global:prompt { 'orig> ' }

. (Join-Path $Root 'fast-shell.ps1')

foreach ($n in $names) {
    $c = Get-Command -Name $n
    if ($c.CommandType -ne 'Application' -or -not $c.Source.StartsWith($bin)) {
        Fail "$n resolves to $($c.CommandType) $($c.Source)"
    }
}
$v = (cat --version | Select-Object -First 1)
if ($v -notmatch '\(fast-shell\)') { Fail "cat --version: $v" }
Write-Host $v
if ((prompt) -ne '(fast-shell) orig> ') { Fail "prompt: $(prompt)" }
if ($env:FAST_SHELL_HOME -ne $Root) { Fail "FAST_SHELL_HOME: $env:FAST_SHELL_HOME" }

# Enabling twice does not duplicate the PATH entry.
. (Join-Path $Root 'fast-shell.ps1')
$sep = [System.IO.Path]::PathSeparator
if ($env:PATH -ne ($bin + $sep + $beforePath)) { Fail "PATH after second activation: $env:PATH" }
if ((prompt) -ne '(fast-shell) orig> ') { Fail "prompt after second activation: $(prompt)" }

deactivate
if ($env:PATH -ne $beforePath) { Fail "PATH after deactivate: $env:PATH" }
if ((prompt) -ne 'orig> ') { Fail "prompt after deactivate: $(prompt)" }
if ($env:FAST_SHELL_HOME) { Fail 'FAST_SHELL_HOME remains' }
foreach ($n in $beforeAliases.Keys) {
    $a = Get-Alias -Name $n -Scope Global -ErrorAction SilentlyContinue
    if (-not $a -or "$($a.Definition)|$($a.Options)" -ne $beforeAliases[$n]) {
        Fail "alias $n was not restored"
    }
}
if (Get-Command -Name fast-shell-deactivate -ErrorAction SilentlyContinue) { Fail 'fast-shell-deactivate remains' }
if (Get-Command -Name deactivate -ErrorAction SilentlyContinue) { Fail 'deactivate remains' }
Write-Host 'smoke.ps1: ok'
