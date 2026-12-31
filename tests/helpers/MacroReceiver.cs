using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// A single background target for both PrintWindow and the input plugin.
// Report the exact messages even if WinForms would consume Enter as a dialog key.
public sealed class MacroReceiver : Form, IMessageFilter {
  [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  readonly Stopwatch clock = Stopwatch.StartNew();
  readonly Bitmap marker = new Bitmap(28, 24);
  readonly Timer timeout = new Timer { Interval = 120000 };

  [STAThread] static void Main(string[] args) {
    SetProcessDpiAwarenessContext(new IntPtr(-4));
    Application.EnableVisualStyles();
    if (args.Length > 3) {
      using (var half = new Bitmap(14, 12)) {
        using (var g = Graphics.FromImage(half)) {
          g.Clear(Color.OrangeRed);
          g.FillRectangle(Brushes.Gold, 2, 2, 10, 8);
        }
        half.Save(args[3], ImageFormat.Png);
      }
    }
    using (var form = new MacroReceiver(args[0], args[1], args[2])) {
      Application.AddMessageFilter(form);
      Application.Run(form);
    }
  }

  MacroReceiver(string title, string template, string absent) {
    Text = title;
    StartPosition = FormStartPosition.CenterScreen;
    AutoScaleMode = AutoScaleMode.None;
    FormBorderStyle = FormBorderStyle.FixedSingle;
    ClientSize = new Size(360, 150);
    BackColor = Color.FromArgb(25, 49, 52);
    using (var g = Graphics.FromImage(marker)) g.Clear(Color.Fuchsia);
    marker.Save(absent, ImageFormat.Png);
    using (var g = Graphics.FromImage(marker)) {
      g.Clear(Color.OrangeRed);
      g.FillRectangle(Brushes.Gold, 4, 4, 20, 16);
    }
    marker.Save(template, ImageFormat.Png);
    Shown += delegate { Console.WriteLine("READY"); };
    timeout.Tick += delegate { Close(); };
    timeout.Start();
  }

  protected override bool ShowWithoutActivation { get { return true; } }
  protected override void OnPaint(PaintEventArgs e) {
    base.OnPaint(e);
    e.Graphics.DrawImageUnscaled(marker, 67, 31);
    TextRenderer.DrawText(e.Graphics, "RMT macro test", Font, ClientRectangle,
      Color.White, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
  }

  public bool PreFilterMessage(ref Message m) {
    if (m.HWnd != Handle) return false;
    if ((m.Msg >= 256 && m.Msg <= 258) || m.Msg == 513 || m.Msg == 514) {
      if (GetForegroundWindow() == Handle) Console.WriteLine("ACTIVATED");
      int xy = unchecked((int)m.LParam.ToInt64());
      Console.WriteLine("{0} {1} {2} {3} {4}", clock.ElapsedMilliseconds,
        m.Msg, m.WParam.ToInt64(), xy & 65535, xy >> 16);
      return true;
    }
    return false;
  }
}
