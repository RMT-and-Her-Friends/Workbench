@echo off
setlocal DisableDelayedExpansion
set "RMT_BUILD_SCRIPT=tools\build-local.py"
"%~dp0build\run-python.cmd" %*
