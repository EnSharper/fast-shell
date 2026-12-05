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
if errorlevel 1 goto :fail_root
echo smoke.cmd: fast-shell.cmd not found in "%ROOT%"
exit /b 1
:fail_enable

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
