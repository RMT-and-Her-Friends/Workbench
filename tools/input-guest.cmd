@echo off
setlocal
if /i not "%USERNAME%"=="WDAGUtilityAccount" exit /b 1
echo START>C:\Results\status.txt
mkdir C:\IsolatedInput || goto failed
copy /y C:\Kit\* C:\IsolatedInput\ >nul || goto failed
cd /d C:\IsolatedInput || goto failed
set "PATH=C:\IsolatedInput;%PATH%"
timeout.exe /t 5 /nobreak >nul
call :test rmt-workbench sandbox_shared_shortcuts || goto failed
call :test rmt-workbench sandbox_priority_processes || goto failed
call :test rmt-input desktop_cancel_releases_drag || goto failed
call :test rmt-input desktop_shared_key_releases_last_holder || goto failed
call :test rmt-macro-service desktop_roundtrip || goto failed
echo FINISHED>>C:\Results\status.txt
exit /b 0

:test
%1-test.exe --ignored %2 --nocapture >C:\Results\%2.log 2>&1 || exit /b 1
findstr.exe /c:"1 passed; 0 failed" C:\Results\%2.log >nul || exit /b 1
echo PASS %2>>C:\Results\status.txt
exit /b 0

:failed
echo FAIL - see guest logs>>C:\Results\status.txt
exit /b 1
