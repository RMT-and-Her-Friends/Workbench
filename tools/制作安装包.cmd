@echo off
setlocal DisableDelayedExpansion
set "RMT_BUILD_SCRIPT=tools\installer\build.py"
"%~dp0build\run-python.cmd" %*
