"""Local picker fixture. Never send system-wide input or export screen contents."""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import runpy
import subprocess
import time

here=Path(__file__).resolve().parent
user=runpy.run_path(str(here/"receiver.py"))["user"]
gdi=c.WinDLL("gdi32")
gdi.CreateSolidBrush.restype=w.HBRUSH
class WindowClass(c.Structure):
    _fields_=[("style",w.UINT),("proc",c.c_void_p),("cls",c.c_int),("win",c.c_int),
              ("instance",w.HINSTANCE),("icon",w.HICON),("cursor",w.HANDLE),("brush",w.HBRUSH),
              ("menu",w.LPCWSTR),("name",w.LPCWSTR)]
wc=WindowClass(proc=c.cast(user.DefWindowProcW,c.c_void_p),brush=gdi.CreateSolidBrush(0xb47234),name="RmtPickFixture")
assert user.RegisterClassW(c.byref(wc))
hwnd=user.CreateWindowExW(8,wc.name,"RMT Picker Test",0x90000000,40,40,340,230,None,None,None,None)
assert hwnd
try:
    proc=subprocess.Popen(["pwsh","-NoProfile","-File",str(here/"workspace.ps1"),"-Picker"],creationflags=subprocess.CREATE_NO_WINDOW,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    while proc.poll() is None:
        msg=w.MSG()
        while user.PeekMessageW(c.byref(msg),None,0,0,1):
            user.DispatchMessageW(c.byref(msg))
        time.sleep(.004)
    print(proc.stdout.read().decode("utf8",errors="replace"))
    raise SystemExit(proc.returncode)
finally:
    user.DestroyWindow(hwnd)
