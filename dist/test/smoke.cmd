@echo off
rem Check fast-shell.cmd of an extracted portable package (used by the release workflow).
rem
rem   dist\test\smoke.cmd <extracted-dir>

if "%~2"=="--long-path" goto :long_path
setlocal
for %%i in ("%~1") do set "ROOT=%%~fi"
if not exist "%ROOT%\fast-shell.cmd" goto :fail_root
echo smoke.cmd: "%ROOT%"
set "BEFORE=%PATH%"
set "PROMPT=orig$G"

call "%ROOT%\fast-shell.cmd"
if errorlevel 1 goto :fail_enable

set "FIRST="
for /f "delims=" %%i in ('where cat') do if not defined FIRST set "FIRST=%%i"
if /i not "%FIRST%"=="%ROOT%\bin\cat.exe" goto :fail_where
cat --version | findstr /c:"(fast-shell)" >nul
if errorlevel 1 goto :fail_version
cat --version
if not "%PROMPT%"=="(fast-shell) orig$G" goto :fail_prompt
if /i not "%PATH%"=="%ROOT%\bin;%BEFORE%" goto :fail_path

rem Enabling twice does not duplicate the PATH entry.
call "%ROOT%\fast-shell.cmd"
if /i not "%PATH%"=="%ROOT%\bin;%BEFORE%" goto :fail_path
if not "%PROMPT%"=="(fast-shell) orig$G" goto :fail_prompt

call "%ROOT%\fast-shell.cmd" --deactivate
if not "%PATH%"=="%BEFORE%" goto :fail_path
if not "%PROMPT%"=="orig$G" goto :fail_prompt
if defined FAST_SHELL_HOME goto :fail_home

rem PATH and PROMPT with quotes, "&", "!" and "^" are kept, and no part of them is run.
rem (They are compared with delayed expansion. "endlocal" below restores PATH.)
set "FSH_INJECTED="
setlocal
set PATH=%SystemRoot%\System32;"C:\fsh a&set FSH_INJECTED=PATH&rem ";C:\fsh!b\bin;C:\fsh^^c;C:\fsh!d!e
set PROMPT=o"r&set FSH_INJECTED=PROMPT&rem "i!g$G
setlocal EnableDelayedExpansion
set "SAVED_PATH=!PATH!"
set "SAVED_PROMPT=!PROMPT!"
setlocal DisableDelayedExpansion
call "%ROOT%\fast-shell.cmd"
if defined FSH_INJECTED goto :fail_injected
setlocal EnableDelayedExpansion
if not "!PATH!"=="!ROOT!\bin;!SAVED_PATH!" goto :fail_special_path
if not "!PROMPT!"=="(fast-shell) !SAVED_PROMPT!" goto :fail_special_prompt
setlocal DisableDelayedExpansion
call "%ROOT%\fast-shell.cmd" --deactivate
if defined FSH_INJECTED goto :fail_injected
setlocal EnableDelayedExpansion
if not "!PATH!"=="!SAVED_PATH!" goto :fail_special_path
if not "!PROMPT!"=="!SAVED_PROMPT!" goto :fail_special_prompt
endlocal & endlocal & endlocal & endlocal & endlocal & endlocal

rem Programs with the names of system programs in the current directory are not run
rem (cmd looks there first unless NoDefaultCurrentDirectoryInExePath is set).
set "NoDefaultCurrentDirectoryInExePath="
set "WORK=%TEMP%\fsh-smoke-%RANDOM%%RANDOM%"
mkdir "%WORK%\cwd"
if not exist "%WORK%\cwd\" goto :fail_tmp
echo @echo doskey^>^>hijacked.txt> "%WORK%\cwd\doskey.bat"
echo @echo cmd^>^>hijacked.txt> "%WORK%\cwd\cmd.bat"
pushd "%WORK%\cwd"
call "%ROOT%\fast-shell.cmd"
call "%ROOT%\fast-shell.cmd" --deactivate
rem The same command line as a double-click in Explorer: opens an interactive cmd
rem (which ends at once, because its input is empty). The outer quotes are escaped
rem so that the ones around the path protect "&" in it.
"%SystemRoot%\System32\cmd.exe" /c ^""%ROOT%\fast-shell.cmd" ^" <nul >"%WORK%\window.txt"
popd
if exist "%WORK%\cwd\hijacked.txt" goto :fail_hijacked
findstr /c:"fast-shell is enabled in this window" "%WORK%\window.txt" >nul
if errorlevel 1 goto :fail_window

rem A folder that is refused leaves the enabled state as it is.
mkdir "%WORK%\nobin"
copy "%ROOT%\fast-shell.cmd" "%WORK%\nobin\" >nul
call "%ROOT%\fast-shell.cmd"
call "%WORK%\nobin\fast-shell.cmd" 2>nul
if not errorlevel 1 goto :fail_nobin
if not "%FAST_SHELL_HOME%"=="%ROOT%" goto :fail_nobin
if not "%PATH%"=="%ROOT%\bin;%BEFORE%" goto :fail_nobin
call "%ROOT%\fast-shell.cmd" --deactivate

rem A long PATH works within the limit of cmd, and is kept as it is beyond that.
rem (L: 8100 characters)
setlocal EnableDelayedExpansion
set "L=C:\fsh\long;C:\fsh"
for /l %%i in (1,1,8) do set "L=!L!;!L!"
set "L=!L!;!L:~0,3236!"
set "PATH=!L:~0,7000!"
set "SAVED_PATH=!PATH!"
setlocal DisableDelayedExpansion
call "%ROOT%\fast-shell.cmd"
if errorlevel 1 goto :fail_long
setlocal EnableDelayedExpansion
if not "!PATH!"=="!ROOT!\bin;!SAVED_PATH!" goto :fail_long
setlocal DisableDelayedExpansion
call "%ROOT%\fast-shell.cmd" --deactivate
if errorlevel 1 goto :fail_long
setlocal EnableDelayedExpansion
if not "!PATH!"=="!SAVED_PATH!" goto :fail_long
rem Too long to enable, or to disable.
set "PATH=!L!"
if not "!PATH:~8099,1!"=="!L:~8099,1!" goto :fail_long
if "!PATH:~8099,1!"=="" goto :fail_long
setlocal DisableDelayedExpansion
call "%ROOT%\fast-shell.cmd"
if not errorlevel 1 goto :fail_long
if defined FAST_SHELL_HOME goto :fail_long
set "FAST_SHELL_HOME=%ROOT%"
call "%ROOT%\fast-shell.cmd" --deactivate
if not errorlevel 1 goto :fail_long
if not defined FAST_SHELL_HOME goto :fail_long
setlocal EnableDelayedExpansion
if not "!PATH!"=="!L!" goto :fail_long
endlocal & endlocal & endlocal & endlocal & endlocal & endlocal & endlocal
rem Longer than cmd itself can set (13200 characters, inherited from another program).
set "FSH_SELF=%~f0"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "$q = [char]34; $env:PATH = 'C:\fsh\bin;' * 1200; $c = 'call ' + $q + $env:FSH_SELF + $q + ' ' + $q + $env:ROOT + $q + ' --long-path'; & $env:SystemRoot\System32\cmd.exe /d /c $c; exit $LASTEXITCODE" <nul
if errorlevel 1 goto :fail_inherited

rem A folder with ";" (the separator of PATH) is refused, and nothing is changed.
mkdir "%WORK%\semi;colon\bin"
copy "%ROOT%\fast-shell.cmd" "%WORK%\semi;colon\" >nul
if not exist "%WORK%\semi;colon\fast-shell.cmd" goto :fail_tmp
call "%WORK%\semi;colon\fast-shell.cmd" 2>nul
if not errorlevel 1 goto :fail_semicolon
if defined FAST_SHELL_HOME goto :fail_semicolon
if not "%PATH%"=="%BEFORE%" goto :fail_path
rmdir /s /q "%WORK%"
echo smoke.cmd: ok
exit /b 0

rem Run by the test of an inherited long PATH above.
:long_path
call "%ROOT%\fast-shell.cmd"
if not errorlevel 1 goto :long_path_enabled
if defined FAST_SHELL_HOME exit /b 12
set "FAST_SHELL_HOME=%ROOT%"
call "%ROOT%\fast-shell.cmd" --deactivate
if not errorlevel 1 exit /b 13
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "if ($env:PATH -cne 'C:\fsh\bin;' * 1200) { exit 14 }" <nul
exit /b
:long_path_enabled
setlocal EnableDelayedExpansion
set "X="
set "X=!PATH!"
echo smoke.cmd: enabled with an inherited long PATH: "!X:~0,300!"
exit /b 11

:fail_root
echo smoke.cmd: fast-shell.cmd not found in "%ROOT%"
exit /b 1
:fail_enable
echo smoke.cmd: fast-shell.cmd failed
exit /b 1
:fail_where
echo smoke.cmd: cat resolves to "%FIRST%"
exit /b 1
:fail_version
echo smoke.cmd: cat --version is not fast-shell
cat --version
exit /b 1
:fail_prompt
echo smoke.cmd: unexpected PROMPT "%PROMPT%"
exit /b 1
:fail_path
echo smoke.cmd: unexpected PATH "%PATH%"
exit /b 1
:fail_home
echo smoke.cmd: FAST_SHELL_HOME remains
exit /b 1
:fail_injected
echo smoke.cmd: a part of %FSH_INJECTED% was run as a command
exit /b 1
:fail_special_path
echo smoke.cmd: PATH with special characters: "!PATH!", expected "!SAVED_PATH!"
exit /b 1
:fail_special_prompt
echo smoke.cmd: PROMPT with special characters: "!PROMPT!", expected "!SAVED_PROMPT!"
exit /b 1
:fail_tmp
echo smoke.cmd: cannot write in "%WORK%"
exit /b 1
:fail_hijacked
echo smoke.cmd: programs in the current directory were run:
type "%WORK%\cwd\hijacked.txt"
exit /b 1
:fail_window
echo smoke.cmd: no interactive cmd was opened:
type "%WORK%\window.txt"
exit /b 1
:fail_nobin
echo smoke.cmd: a folder without bin was not refused, or changed the enabled state
exit /b 1
:fail_long
echo smoke.cmd: long PATH was not handled: errorlevel=%ERRORLEVEL%, FAST_SHELL_HOME="%FAST_SHELL_HOME%"
exit /b 1
:fail_inherited
echo smoke.cmd: inherited long PATH was not handled: %ERRORLEVEL%
exit /b 1
:fail_semicolon
echo smoke.cmd: a folder with ";" was not refused
exit /b 1
