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
  [DllImport("user32.dll")] static extern void mouse_event(uint flags,int dx,int dy,int data,UIntPtr extra);
  [DllImport("user32.dll")] static extern void keybd_event(byte key,byte code,uint flags,UIntPtr extra);
  static IntPtr hwnd;
  static System.Drawing.Point center;
  static void Guard(){
    if(GetForegroundWindow()!=hwnd || WindowFromPoint(center)!=hwnd) throw new Exception("fixture not foreground");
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
    var w=new Window {Title=args[0],Width=380,Height=300,Content=panel,ShowActivated=false,
      WindowStartupLocation=WindowStartupLocation.CenterScreen};
    var other=new Window {Title=args[0]+" other",Width=280,Height=150,Topmost=true};
    w.PreviewKeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.F8)Console.WriteLine("F8 A");};
    other.PreviewKeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.F8)Console.WriteLine("F8 B");};
    w.ContentRendered+=delegate{
      hwnd=new WindowInteropHelper(w).Handle;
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
