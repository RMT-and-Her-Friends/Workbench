using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;

// Only the guest fixture can activate its own title bar. This runs before
// capture, never clicks through another window, and restores the pointer.
static class SandboxFocus {
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd,out Rectangle rect);
  [DllImport("user32.dll")] static extern bool GetCursorPos(out Point point);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,int x,int y,int data,UIntPtr extra);
  public static void Activate(IntPtr hwnd) {
    if(!String.Equals(Environment.UserName,"WDAGUtilityAccount",StringComparison.OrdinalIgnoreCase)
       || Environment.GetEnvironmentVariable("RMT_SANDBOX_FOCUS")!="1" || GetForegroundWindow()==hwnd)return;
    Point old;
    Rectangle rect;
    if(!GetWindowRect(hwnd,out rect)||!GetCursorPos(out old))return;
    var title=new Point(rect.Left+80,rect.Top+17);
    if(WindowFromPoint(title)!=hwnd || !SetCursorPos(title.X,title.Y))return;
    try {
      Thread.Sleep(80);
      Point current;
      if(!GetCursorPos(out current)||current!=title||WindowFromPoint(title)!=hwnd)return;
      mouse_event(2,0,0,0,UIntPtr.Zero);
      mouse_event(4,0,0,0,UIntPtr.Zero);
    } finally {SetCursorPos(old.X,old.Y);}
  }
}
