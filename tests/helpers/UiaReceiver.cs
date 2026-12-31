using System;
using System.Text;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Threading;

// Report actual WPF changes independently of the tool's success response.
static class UiaReceiver {
  static T Identify<T>(T control, string id, string name) where T : Control {
    AutomationProperties.SetAutomationId(control, id);
    AutomationProperties.SetName(control, name);
    control.Margin = new Thickness(4);
    return control;
  }

  static GroupBox Section(string id, string name) {
    var button = Identify(new Button { Content = "Apply" }, id + "Button", "Apply");
    button.Click += delegate { Console.WriteLine("CLICK " + id); };
    return Identify(new GroupBox { Header = name, Content = button }, id, name);
  }

  [STAThread] static void Main(string[] args) {
    var panel = new StackPanel { Margin = new Thickness(10) };
    panel.Children.Add(Section("first", "Source"));
    panel.Children.Add(Section("second", "Destination"));
    var edit = Identify(new TextBox(), "message", "Message");
    edit.TextChanged += delegate {
      Console.WriteLine("TEXT " + Convert.ToBase64String(Encoding.UTF8.GetBytes(edit.Text)));
    };
    panel.Children.Add(edit);
    var password = Identify(new PasswordBox { Password = args[1] }, "secret", "Secret");
    password.PasswordChanged += delegate { Console.WriteLine("PASSWORD CHANGED"); };
    panel.Children.Add(password);
    var disabled = Identify(new Button { Content = "Unavailable", IsEnabled = false }, "disabled", "Unavailable");
    disabled.Click += delegate { Console.WriteLine("DISABLED CLICK"); };
    panel.Children.Add(disabled);
    panel.Children.Add(Identify(new CheckBox { IsChecked = true, Content = "Ready" }, "ready", "Ready"));
    panel.Children.Add(Identify(new TextBox { IsReadOnly = true }, "locked", "Locked"));
    var window = new Window {
      Title = args[0], Content = panel, Width = 340, SizeToContent = SizeToContent.Height,
      ShowActivated = false, WindowStartupLocation = WindowStartupLocation.CenterScreen
    };
    window.ContentRendered += delegate {
      if(args.Length>2){
        // Exact device pixels, independent of WebView zoom and occlusion.
        var tile = new System.Drawing.Bitmap(32,32);
        var colors = new [] {0x00be80,0x132643,0xff7fc0};
        for(int y=0;y<32;y++) for(int x=0;x<32;x++)
          tile.SetPixel(x,y,System.Drawing.Color.FromArgb(255,System.Drawing.Color.FromArgb(colors[(x/4+8*(y/4))%3])));
        tile.SetPixel(16,16,System.Drawing.Color.FromArgb(175,6,115));
        tile.Save(args[2],System.Drawing.Imaging.ImageFormat.Png);
        var board = new System.Windows.Forms.Form {
          FormBorderStyle=System.Windows.Forms.FormBorderStyle.None, ShowInTaskbar=false,
          StartPosition=System.Windows.Forms.FormStartPosition.Manual,
          Bounds=new System.Drawing.Rectangle(80,120,350,88), TopMost=true,
          BackColor=System.Drawing.Color.White,
          BackgroundImage=tile, BackgroundImageLayout=System.Windows.Forms.ImageLayout.None
        };
        board.Controls.Add(new System.Windows.Forms.Label {
          Text="67235948", Left=45, Top=10, Width=290, Height=70,
          Font=new System.Drawing.Font("Arial",40), ForeColor=System.Drawing.Color.Black
        });
        board.Show();
      }
      Console.WriteLine("READY");
    };
    var timer = new DispatcherTimer { Interval = TimeSpan.FromMinutes(2) };
    timer.Tick += delegate { window.Close(); };
    timer.Start();
    new Application().Run(window);
  }
}
