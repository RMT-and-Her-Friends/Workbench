@echo off
setlocal
chcp 65001 >nul
pushd "%~dp0" || exit /b 1
set "runtime=python"
if exist "%USERPROFILE%\anaconda3\python.exe" set "runtime=%USERPROFILE%\anaconda3\python.exe"
if defined RMT_BUILD_PYTHON set "runtime=%RMT_BUILD_PYTHON%"
"%runtime%" -I -B -X utf8 tools\installer\build.py %*
set "result=%errorlevel%"
popd
if "%~1"=="" pause
exit /b %result%
