using System;
using System.Threading;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;
using System.Windows.Interop;
using System.Windows.Threading;

// Interactive only. Bail out before injecting anything unless the exact
// private window is active and the pointer is inside its button.
static class RecordReceiver {
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr handle);
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(System.Drawing.Point point);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern bool GetCursorPos(out System.Drawing.Point point);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint thread);
  [DllImport("user32.dll",SetLastError=true)] static extern bool GetUserObjectInformationW(IntPtr obj,int index,out int value,int size,out int needed);
  static bool InputDesktop(){
    int active,needed;
    if(!GetUserObjectInformationW(GetThreadDesktop(GetCurrentThreadId()),6,out active,4,out needed))
      throw new Exception("Cannot check input desktop: "+Marshal.GetLastWin32Error());
    return active!=0;
  }
  [DllImport("user32.dll",SetLastError=true)] static extern bool RegisterHotKey(IntPtr window,int id,uint modifiers,uint key);
  [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr window,int id);
  [StructLayout(LayoutKind.Sequential)]
  struct KeyInput { public ushort vk, scan; public uint flags,time; public UIntPtr extra; }
  [StructLayout(LayoutKind.Explicit,Size=32)]
  struct Payload { [FieldOffset(0)] public KeyInput key; }
  [StructLayout(LayoutKind.Sequential)]
  struct Input { public uint type; public Payload data; }
  [DllImport("user32.dll",SetLastError=true)] static extern uint SendInput(uint count,Input[] input,int size);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code,uint type);
  static void SendKey(byte vk,bool release){
    var input=new Input{type=1};
    input.data.key.vk=vk;
    input.data.key.scan=(ushort)MapVirtualKey(vk,0);
    input.data.key.flags=release?2u:0u;
    if(SendInput(1,new[]{input},Marshal.SizeOf(typeof(Input)))!=1)
      throw new Exception("SendInput rejected: "+Marshal.GetLastWin32Error());
  }
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,int dx,int dy,int data,UIntPtr extra);
  [DllImport("user32.dll")] static extern void keybd_event(byte key,byte code,uint flags,UIntPtr extra);
  static IntPtr hwnd;
  static System.Drawing.Point center;
  static void Guard(){
    if(GetForegroundWindow()!=hwnd) throw new Exception("fixture not foreground");
    if(WindowFromPoint(center)!=hwnd) throw new Exception("fixture button obscured");
  }
  static void Key(byte code){
    Guard();
    keybd_event(code,0,0,UIntPtr.Zero);
    try { Thread.Sleep(90); } finally { keybd_event(code,0,2,UIntPtr.Zero); }
    Thread.Sleep(80);
  }
  static void Demo(string command){
    Guard();
    foreach(var code in new int[]{1,2,16,17,18,91,92,65,0x23,0x73,0x77})
      if(GetAsyncKeyState(code)<0) throw new Exception("keyboard or mouse busy");
    if(command=="skip"){Key(0x77);return;}
    if(command=="probe-f8"||command=="probe-f7"){
      if(!InputDesktop())throw new Exception("fixture desktop is not receiving input");
      byte vk=command=="probe-f8"?(byte)0x77:(byte)0x76;
      if(GetAsyncKeyState(vk)<0) throw new Exception("function key busy");
      if(!RegisterHotKey(IntPtr.Zero,1,0,vk)) throw new Exception(command+" unavailable: "+Marshal.GetLastWin32Error());
      if(!UnregisterHotKey(IntPtr.Zero,1)) throw new Exception("hotkey release failed");
      Guard();
      SendKey(vk,false);
      try{
        Thread.Sleep(60);
        Console.WriteLine(command+" down="+(GetAsyncKeyState(vk)<0));
        Thread.Sleep(100);
      }finally{SendKey(vk,true);}
      Thread.Sleep(180);
      Guard();
      return;
    }
    if(command=="plain"){Key(65);return;}
    if(command=="emergency"){
      keybd_event(17,0,0,UIntPtr.Zero);
      try {
        keybd_event(18,0,0,UIntPtr.Zero);
        try{Key(0x23);}finally{keybd_event(18,0,2,UIntPtr.Zero);}
      }finally{keybd_event(17,0,2,UIntPtr.Zero);}
      return;
    }
    if(command=="keys"){
      Key(65); // ordinary text must not appear in the draft
      Key(0x77);
      Guard();
      keybd_event(17,0,0,UIntPtr.Zero);
      try {Thread.Sleep(100);Key(65);} finally {keybd_event(17,0,2,UIntPtr.Zero);}
      return;
    }
    System.Drawing.Point old;
    if(!GetCursorPos(out old)||!SetCursorPos(center.X,center.Y))throw new Exception("cursor unavailable");
    try {
      Thread.Sleep(120);
      Guard();
      System.Drawing.Point p;
      if(!GetCursorPos(out p)||p!=center)throw new Exception("cursor moved");
      if(command=="move"){
        mouse_event(1,5,0,0,UIntPtr.Zero);
        Thread.Sleep(180);
        return;
      }
      mouse_event(2,0,0,0,UIntPtr.Zero);
      try {
        Thread.Sleep(90);
        if(command=="drag"){Guard();SetCursorPos(center.X+20,center.Y+8);Thread.Sleep(100);}
      } finally {mouse_event(4,0,0,0,UIntPtr.Zero);}
      Thread.Sleep(120);
      if(command=="drag"){Guard();mouse_event(0x800,0,0,120,UIntPtr.Zero);Thread.Sleep(100);}
    } finally {SetCursorPos(old.X,old.Y);}
  }
  [STAThread] static void Main(string[] args){
    var save = new Button{Content="Test Button",Margin=new Thickness(30)};
    AutomationProperties.SetAutomationId(save,"TestSave");
    save.Click+=delegate{Console.WriteLine("CLICK");};
    var edit=new TextBox{Height=28};
    AutomationProperties.SetAutomationId(edit,"TestText");
    var secret=new PasswordBox{Height=28};
    AutomationProperties.SetAutomationId(secret,"TestSecret");
    var panel=new DockPanel();
    DockPanel.SetDock(edit,Dock.Top);panel.Children.Add(edit);
    DockPanel.SetDock(secret,Dock.Top);panel.Children.Add(secret);
    panel.Children.Add(save);
    var w=new Window {Title=args[0],Width=380,Height=300,Content=panel,ShowActivated=args.Length>1 && args[1]=="--preview-only",
      WindowStartupLocation=WindowStartupLocation.CenterScreen};
    var other=new Window {Title=args[0]+" other",Width=280,Height=150,Topmost=true};
    w.PreviewKeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.F8)Console.WriteLine("F8 A");};
    w.PreviewKeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.F7)Console.WriteLine("F7 A");};
    w.PreviewKeyUp+=(s,e)=>{
      if(e.Key==System.Windows.Input.Key.F7||e.Key==System.Windows.Input.Key.F8)
        Console.WriteLine(e.Key+" UP");
    };
    other.PreviewKeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.F8)Console.WriteLine("F8 B");};
    w.ContentRendered+=delegate{
      hwnd=new WindowInteropHelper(w).Handle;
      if (Environment.GetEnvironmentVariable("RMT_SANDBOX_FOCUS")=="1" && Environment.UserName=="WDAGUtilityAccount") {
        w.Topmost=true;
        SandboxFocus.Activate(hwnd);
      }
      Console.WriteLine("READY");
      new Thread(new ThreadStart(delegate {
        string command;
        while((command=Console.ReadLine())!=null)try{
          if(command=="focus"){
            w.Dispatcher.Invoke(new Action(delegate{
              other.Hide();
              w.Topmost=true;
              w.Activate();
              SetForegroundWindow(hwnd);
              save.Focus();
              var pt=save.PointToScreen(new Point(save.ActualWidth/2,save.ActualHeight/2));
              center=new System.Drawing.Point((int)pt.X,(int)pt.Y);
            }));
            Thread.Sleep(220); Guard();
          }else if(command=="ready"){
            w.Dispatcher.Invoke(new Action(delegate{
              other.Topmost=false;
              other.ShowActivated=false;
              other.Show();
            }));
          }else if(command=="edit"||command=="secret"){
            bool password=command=="secret";
            w.Dispatcher.Invoke(new Action(delegate{
              if(password)secret.Focus();else edit.Focus();
            }));
            Thread.Sleep(450);
            Demo("plain");
            if(!password){
              Thread.Sleep(250);
              w.Dispatcher.Invoke(new Action(delegate{edit.Text="若梦兔 123";}));
            }
            Thread.Sleep(450);
          }else if(command=="away"){
            var second=(IntPtr)w.Dispatcher.Invoke(new Func<IntPtr>(delegate{
              other.Show();
              other.Activate();
              return new WindowInteropHelper(other).Handle;
            }));
            Thread.Sleep(250);
            if(GetForegroundWindow()!=second)throw new Exception("second fixture not foreground");
            foreach(var code in new int[]{16,17,18,91,92,0x77})
              if(GetAsyncKeyState(code)<0) throw new Exception("keyboard busy");
            keybd_event(0x77,0,0,UIntPtr.Zero);
            try{Thread.Sleep(90);}finally{keybd_event(0x77,0,2,UIntPtr.Zero);}
          }else Demo(command);
          Console.WriteLine("DONE "+command);
        }catch(Exception e){Console.WriteLine("FAIL "+e.Message);}
      })){IsBackground=true}.Start();
    };
    var timer=new DispatcherTimer{Interval=TimeSpan.FromMinutes(2)};
    timer.Tick+=delegate{w.Close();};
    timer.Start();
    new Application().Run(w);
  }
}
