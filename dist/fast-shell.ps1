<#
.SYNOPSIS
Enable fast-shell in PowerShell (Windows PowerShell 5.1 and PowerShell 7).

.DESCRIPTION
Dot-source this script to enable fast-shell in the current PowerShell session:

    . C:\path\to\fast-shell\fast-shell.ps1

It puts the bin folder next to this script at the front of PATH and, in this
session only, removes the aliases and functions whose names collide with the
commands in bin (for example "cat" -> Get-Content, and "sort" / "tee" in
Windows PowerShell 5.1), so that the fast-shell commands are used. The list
of names comes from the files in bin, so new commands need no change here.
"(fast-shell) " is added to the prompt unless $env:FAST_SHELL_DISABLE_PROMPT
is set.

Run "fast-shell-deactivate" (or "deactivate") to undo all of this.

When the script is run without dot-sourcing (for example "Run with PowerShell"
from Explorer), it starts a new interactive PowerShell with fast-shell enabled.
Type "exit" to leave it.

This file is kept ASCII-only because Windows PowerShell 5.1 reads scripts
without a BOM in the ANSI code page.
#>

if ($MyInvocation.InvocationName -ne '.') {
    # Not dot-sourced: changes to aliases and the prompt would be lost when the
    # script ends, so open a nested interactive session instead.
    $fsh_exe = (Get-Process -Id $PID).Path
    # (PowerShell also treats the curly quotes U+2018 - U+201B as single quotes.)
    $fsh_script = [System.Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent(
        $MyInvocation.MyCommand.Path)
    & $fsh_exe -NoExit -NoLogo -Command ". '$fsh_script'"
    exit $LASTEXITCODE
}

# Already enabled: disable first so that PATH has no duplicate entries.
if (Get-Command -Name fast-shell-deactivate -CommandType Function -ErrorAction SilentlyContinue) {
    fast-shell-deactivate
}

function global:_FastShellRemoveFromPath([string] $Dir) {
    $sep = [System.IO.Path]::PathSeparator
    # Keep the other entries as they are (including empty ones).
    $kept = @($env:PATH -split [regex]::Escape($sep) | Where-Object {
            $_ -eq '' -or $_.TrimEnd('\', '/') -ne $Dir.TrimEnd('\', '/')
        })
    $env:PATH = $kept -join $sep
}

# The default prompt of PowerShell, used when the original prompt is lost.
function global:_FastShellDefaultPrompt {
    "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
}

# A child session of an enabled session has no functions but inherits PATH and
# FAST_SHELL_HOME: drop that (possibly another version's) bin folder from PATH.
if ($env:FAST_SHELL_HOME) {
    _FastShellRemoveFromPath (Join-Path $env:FAST_SHELL_HOME 'bin')
}

$global:_FastShellRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$global:_FastShellBin = Join-Path $global:_FastShellRoot 'bin'
$fsh_error = $null
if (-not (Test-Path -LiteralPath $global:_FastShellBin -PathType Container)) {
    $fsh_error = 'fast-shell: bin folder not found next to fast-shell.ps1'
} elseif ($global:_FastShellBin.Contains([string][System.IO.Path]::PathSeparator)) {
    # PATH would be split there into unrelated (even relative) folders.
    $fsh_error = "fast-shell: cannot be enabled in a folder whose path contains '$([System.IO.Path]::PathSeparator)'"
}
if ($fsh_error) {
    Remove-Variable -Name _FastShellRoot, _FastShellBin -Scope Global
    Remove-Item -Path Function:_FastShellRemoveFromPath, Function:_FastShellDefaultPrompt -Force
    Write-Error $fsh_error
    return
}

function global:fast-shell-deactivate {
    # "deactivate nondestructive" is how the activate script of Python venv
    # calls an existing deactivate; ignore it so that both can be used.
    if ($args.Count -gt 0 -and $args[0] -eq 'nondestructive') { return }

    if ($global:_FastShellBin) { _FastShellRemoveFromPath $global:_FastShellBin }
    Remove-Item -Path Env:FAST_SHELL_HOME -ErrorAction SilentlyContinue

    foreach ($a in @($global:_FastShellRemovedAliases)) {
        if ($null -eq $a) { continue }
        if (-not (Test-Path -LiteralPath "Alias:$($a.Name)")) {
            Set-Alias -Name $a.Name -Value $a.Definition -Description $a.Description `
                -Option $a.Options -Scope Global -Force
        }
    }
    foreach ($f in @($global:_FastShellRemovedFunctions)) {
        if ($null -eq $f) { continue }
        if (-not (Test-Path -LiteralPath "Function:$($f.Name)")) {
            Set-Item -Path "Function:global:$($f.Name)" -Value $f.ScriptBlock -Options $f.Options -Force
        }
    }

    if ($global:_FastShellOldPrompt) {
        Set-Item -Path Function:global:prompt -Value $global:_FastShellOldPrompt -Force
    } elseif ("$function:prompt" -match '_FastShellOldPrompt') {
        # Our prompt whose original is lost (for example restored by the
        # deactivate of Python venv): fall back to the default prompt.
        Set-Item -Path Function:global:prompt -Value ${function:_FastShellDefaultPrompt} -Force
    }

    $own = Get-Command -Name deactivate -CommandType Function -ErrorAction SilentlyContinue
    if ($own -and $own.Definition -match 'fast-shell-deactivate') {
        Remove-Item -Path Function:deactivate -Force
    }
    Remove-Variable -Name _FastShellRoot, _FastShellBin, _FastShellRemovedAliases, `
        _FastShellRemovedFunctions, _FastShellOldPrompt -Scope Global -ErrorAction SilentlyContinue
    Remove-Item -Path Function:_FastShellRemoveFromPath, Function:_FastShellDefaultPrompt, `
        Function:fast-shell-deactivate -Force
}

# Drop the same folder if it remains in PATH, then put it at the front.
_FastShellRemoveFromPath $global:_FastShellBin
$env:PATH = $global:_FastShellBin + [System.IO.Path]::PathSeparator + $env:PATH
$env:FAST_SHELL_HOME = $global:_FastShellRoot

# Command names: the files in bin ("cat.exe" -> "cat"; no extension on Unix).
$fsh_names = @(Get-ChildItem -LiteralPath $global:_FastShellBin -File | ForEach-Object {
        if ($_.Extension -eq '.exe') { $_.BaseName } else { $_.Name }
    })

# Aliases and functions take precedence over executables in PATH, so remove the
# colliding ones (from the global scope, where the built-in ones live).
$global:_FastShellRemovedAliases = @()
$global:_FastShellRemovedFunctions = @()
$global:_FastShellOldPrompt = $null
foreach ($fsh_name in $fsh_names) {
    $fsh_alias = Get-Alias -Name $fsh_name -Scope Global -ErrorAction SilentlyContinue
    if ($fsh_alias) {
        try {
            Remove-Item -LiteralPath "Alias:$fsh_name" -Force -ErrorAction Stop
            $global:_FastShellRemovedAliases += [pscustomobject]@{
                Name        = $fsh_alias.Name
                Definition  = $fsh_alias.Definition
                Description = $fsh_alias.Description
                Options     = $fsh_alias.Options
            }
        } catch {
            Write-Warning "fast-shell: cannot remove alias '$fsh_name': $_"
        }
    }
    $fsh_func = Get-Item -LiteralPath "Function:$fsh_name" -ErrorAction SilentlyContinue
    if ($fsh_func) {
        try {
            Remove-Item -LiteralPath "Function:$fsh_name" -Force -ErrorAction Stop
            $global:_FastShellRemovedFunctions += [pscustomobject]@{
                Name        = $fsh_func.Name
                ScriptBlock = $fsh_func.ScriptBlock
                Options     = $fsh_func.Options
            }
        } catch {
            Write-Warning "fast-shell: cannot remove function '$fsh_name': $_"
        }
    }
}

if (-not $env:FAST_SHELL_DISABLE_PROMPT) {
    # If the current prompt is ours (for example restored by the deactivate of
    # Python venv), saving it as the original would make it call itself.
    if ("$function:prompt" -notmatch '_FastShellOldPrompt') {
        $global:_FastShellOldPrompt = $function:prompt
    }
    function global:prompt {
        # Works (and works under Set-StrictMode) even after fast-shell-deactivate
        # removed the variable, as can happen together with Python venv.
        $old = Get-Variable -Name _FastShellOldPrompt -Scope Global -ValueOnly -ErrorAction SilentlyContinue
        $prefix = if (Test-Path -Path Env:FAST_SHELL_HOME) { '(fast-shell) ' } else { '' }
        if ($old) {
            $prefix + (& $old)
        } else {
            $prefix + "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
        }
    }
}

# "deactivate" is also defined by Python venv and others; do not overwrite it.
if (-not (Get-Command -Name deactivate -ErrorAction SilentlyContinue)) {
    function global:deactivate { fast-shell-deactivate @args }
}

Remove-Variable -Name fsh_error, fsh_names, fsh_name, fsh_alias, fsh_func -ErrorAction SilentlyContinue
