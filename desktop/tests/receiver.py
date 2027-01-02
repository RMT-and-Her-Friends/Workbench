"""Win32 message targets owned by the test process."""
import ctypes as c
from ctypes import wintypes as w

user = c.WinDLL("user32", use_last_error=True)
# The assertion below uses physical client pixels, regardless of monitor scale.
user.SetThreadDpiAwarenessContext.argtypes = [c.c_void_p]
user.SetThreadDpiAwarenessContext.restype = c.c_void_p
if not user.SetThreadDpiAwarenessContext(-4):
    raise c.WinError(c.get_last_error())
user.CreateWindowExW.restype = w.HWND
user.CreateWindowExW.argtypes = [
    w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, c.c_int, c.c_int, c.c_int, c.c_int,
    w.HWND, w.HMENU, w.HINSTANCE, c.c_void_p,
]
user.ShowWindow.argtypes = [w.HWND, c.c_int]
user.DestroyWindow.argtypes = [w.HWND]
user.DispatchMessageW.argtypes = [c.POINTER(w.MSG)]
user.DispatchMessageW.restype = c.c_ssize_t

def receiver(name, x):
    hwnd = user.CreateWindowExW(0, "STATIC", name, 0xcf0000, x, 80, 280, 120,
                                None, None, None, None)
    if not hwnd:
        raise c.WinError(c.get_last_error())
    user.ShowWindow(hwnd, 4)
    return hwnd
