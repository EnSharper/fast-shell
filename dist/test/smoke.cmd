@echo off
rem Check fast-shell.cmd of an extracted portable package (used by the release workflow).
rem
rem   dist\test\smoke.cmd <extracted-dir>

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
:fail_semicolon
echo smoke.cmd: a folder with ";" was not refused
exit /b 1
