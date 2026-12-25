@echo off
rem Enable fast-shell in the Windows Command Prompt (cmd.exe).
rem
rem   Double-click (or "cmd /c fast-shell.cmd"):
rem       opens an interactive cmd with fast-shell enabled. Type "exit" to close it.
rem   Run from an open cmd ("C:\...\fast-shell.cmd", or "call" from a batch file):
rem       enables fast-shell in that cmd session.
rem   fast-shell.cmd --deactivate, or the "fast-shell-deactivate" macro:
rem       disables it again.
rem
rem The bin folder next to this script is put at the front of PATH, so its commands
rem take precedence over System32 and other folders. cmd built-in commands
rem (echo, mkdir, type, ...) still take precedence over PATH.
rem "(fast-shell) " is added to the prompt unless FAST_SHELL_DISABLE_PROMPT is set.
rem
rem This file is kept ASCII-only so that cmd parses it the same way in any code page.

if "%~1"=="/?" goto :usage
if /i "%~1"=="--help" goto :usage
if /i "%~1"=="--deactivate" goto :deactivate
if not "%~1"=="" goto :bad_option

if not exist "%~dp0bin\" goto :no_bin

rem PATH would be split at ";" into unrelated (even relative) folders.
set "_FSH_HOME=%~dp0"
if not "%_FSH_HOME:;=%"=="%_FSH_HOME%" goto :bad_folder
set "_FSH_HOME="

rem Already enabled (in this session or in a parent): disable first so that
rem PATH does not get duplicate entries.
if defined FAST_SHELL_HOME call :disable

set "FAST_SHELL_HOME=%~dp0"
set "FAST_SHELL_HOME=%FAST_SHELL_HOME:~0,-1%"

rem PATH and PROMPT may contain quotes, "&", "!" and "^". Expanding them with percent
rem signs would let cmd run the text after a quote and "&", so expand them with
rem delayed expansion, and carry them over endlocal in a "for" variable (it is
rem expanded after endlocal, when delayed expansion is off again).
setlocal EnableDelayedExpansion
set "_fsh_path=!FAST_SHELL_HOME!\bin;!PATH!"
for /f "delims=" %%V in (""!_fsh_path!"") do endlocal & set "PATH=%%~V"

if defined FAST_SHELL_DISABLE_PROMPT goto :prompt_done
if not defined PROMPT set "PROMPT=$P$G"
setlocal EnableDelayedExpansion
for /f "delims=" %%V in (""!PROMPT!"") do endlocal & set "FAST_SHELL_OLD_PROMPT=%%~V" & set "PROMPT=(fast-shell) %%~V"
:prompt_done

rem System programs are run by full path, because cmd looks for commands in the
rem current directory first.
"%SystemRoot%\System32\doskey.exe" fast-shell-deactivate="%~f0" --deactivate >nul 2>&1

rem Started by double-click (Explorer runs: cmd.exe /c ""...\fast-shell.cmd" ")?
rem Then the settings would be lost when this script ends, so open an interactive cmd.
setlocal EnableDelayedExpansion
set "_fsh_new_window="
set "_fsh_cmdline=!CMDCMDLINE!"
if /i not "!_fsh_cmdline:%~nx0=!"=="!_fsh_cmdline!" if /i not "!_fsh_cmdline: /c =!"=="!_fsh_cmdline!" set "_fsh_new_window=1"
endlocal & set "_FSH_NEW_WINDOW=%_fsh_new_window%"
if not defined _FSH_NEW_WINDOW exit /b 0
set "_FSH_NEW_WINDOW="
title fast-shell
echo fast-shell is enabled in this window: "%FAST_SHELL_HOME%\bin"
echo Type "fast-shell-deactivate" to disable it, or "exit" to close the window.
"%SystemRoot%\System32\cmd.exe" /k
exit /b

:deactivate
call :disable
"%SystemRoot%\System32\doskey.exe" fast-shell-deactivate= >nul 2>&1
exit /b 0

rem Remove "%FAST_SHELL_HOME%\bin;" from PATH and restore the prompt.
rem (If the folder contains "!", "=" or "^", PATH is not restored correctly: with
rem delayed expansion cmd removes "^" from the folder name in the substitution
rem below, and "!" and "=" cannot be used in it.)
:disable
if not defined FAST_SHELL_HOME goto :disable_prompt
setlocal EnableDelayedExpansion
set "_fsh_path=;!PATH!;"
set "_fsh_path=!_fsh_path:;%FAST_SHELL_HOME%\bin;=;!"
set "_fsh_path=!_fsh_path:~1,-1!"
for /f "delims=" %%V in (""!_fsh_path!"") do endlocal & set "PATH=%%~V"
set "FAST_SHELL_HOME="
:disable_prompt
if not defined FAST_SHELL_OLD_PROMPT exit /b 0
setlocal EnableDelayedExpansion
for /f "delims=" %%V in (""!FAST_SHELL_OLD_PROMPT!"") do endlocal & set "PROMPT=%%~V"
set "FAST_SHELL_OLD_PROMPT="
exit /b 0

:usage
echo Usage: %~nx0 [--deactivate]
echo.
echo   Without arguments, enables fast-shell in the current cmd session
echo   (or opens a new interactive cmd when started by double-click).
echo   --deactivate  disables fast-shell in the current cmd session.
exit /b 0

:bad_option
echo fast-shell: unknown option: %1 1>&2
echo Usage: %~nx0 [--deactivate] 1>&2
exit /b 2

:bad_folder
set "_FSH_HOME="
echo fast-shell: cannot be enabled in a folder whose path contains ";" 1>&2
exit /b 1

:no_bin
echo fast-shell: bin folder not found next to %~nx0 1>&2
exit /b 1
