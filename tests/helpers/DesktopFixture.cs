using System;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// Keep test targets in a dedicated application. Only its own controls and
// windows are exposed, and the parent must verify its identity before use.
static class DesktopFixture {
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr window, int command);

  [STAThread]
  static void Main(string[] args) {
    var process = Process.GetCurrentProcess();
    var timer = new Timer { Interval = 45000 };
    timer.Tick += delegate { Environment.Exit(2); };
    timer.Start();
    switch (args[0]) {
      case "uia": Controls(process.Id); break;
      case "window": Window(process, true); break;
      case "process": Window(process, false); break;
      default: throw new ArgumentException();
    }
    GC.KeepAlive(timer);
  }

  static void Window(Process process, bool move) {
    // Match the desktop service's physical pixels on scaled displays.
    if (move && SetThreadDpiAwarenessContext((IntPtr)(-4)) == IntPtr.Zero)
      throw new InvalidOperationException("Cannot establish per-monitor DPI awareness");
    Application.EnableVisualStyles();
    var form = new Form {
      Text = move ? Environment.GetEnvironmentVariable("RMT_TEST_WINDOW") : "RMT disposable process " + process.Id,
      StartPosition = FormStartPosition.CenterScreen, AutoScaleMode = AutoScaleMode.None,
      MinimumSize = new Size(300, 200), Size = new Size(400, 240)
    };
    if (!move) form.WindowState = FormWindowState.Minimized;
    form.Shown += delegate {
      if (move) ShowWindow(form.Handle, 5);
      form.BeginInvoke(new Action(() => {
        form.Update();
        Console.WriteLine("READY " + process.Id + (move ? "" : ":" + process.StartTime.ToFileTimeUtc()));
      }));
    };
    Application.Run(form);
    Console.WriteLine("CLOSED");
  }

  static void Controls(int pid) {
    var window = (System.Windows.Window)System.Windows.Markup.XamlReader.Parse(@"
<Window xmlns=""http://schemas.microsoft.com/winfx/2006/xaml/presentation""
        ShowActivated=""False"" Width=""320"" Height=""230"">
  <StackPanel Margin=""8"">
    <TextBox AutomationProperties.AutomationId=""message"" AutomationProperties.Name=""Message""/>
    <PasswordBox AutomationProperties.AutomationId=""secret"" Name=""secret""/>
    <CheckBox AutomationProperties.AutomationId=""ready"" Content=""Ready"" IsChecked=""True""/>
    <ListBox SelectionMode=""Multiple"">
      <ListBoxItem AutomationProperties.AutomationId=""option"" Content=""Alpha""/>
    </ListBox>
    <Button Content=""Duplicate""/>
    <Button Content=""Duplicate""/>
  </StackPanel>
</Window>");
    window.Title = Environment.GetEnvironmentVariable("RMT_P1_TITLE");
    ((System.Windows.Controls.PasswordBox)window.FindName("secret")).Password =
      Environment.GetEnvironmentVariable("RMT_P1_SECRET");
    var surface = new Form {
      Text = window.Title + " GDI", BackColor = Color.SeaGreen, ClientSize = new Size(180, 100)
    };
    window.ContentRendered += delegate {
      surface.Show();
      surface.Update();
      Console.WriteLine("READY " + pid);
    };
    new System.Windows.Application().Run(window);
  }
}
