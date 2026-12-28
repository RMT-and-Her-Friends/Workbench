using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;
// Separate GUI thread, no focus and no default click handler that could
// activate the target in response to a posted button message.
public sealed class BackgroundReceiver : Form {
  public static void Start(string name) {
    var worker = new Thread(new ThreadStart(delegate {
      var receiver = new BackgroundReceiver();
      receiver.Text = name;
      receiver.StartPosition = FormStartPosition.CenterScreen;
      receiver.ClientSize = new System.Drawing.Size(300,140);
      receiver.Shown += delegate { Console.WriteLine("BACK_READY"); };
      Application.Run(receiver);
    }));
    worker.IsBackground = true;
    worker.SetApartmentState(ApartmentState.STA);
    worker.Start();
  }
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override void WndProc(ref Message m) {
    if ((m.Msg >= 256 && m.Msg <= 258) || (m.Msg >= 512 && m.Msg <= 514) || m.Msg == 522) {
      if (FixtureWindow.GetForegroundWindow() == Handle) Console.WriteLine("BACK_ACTIVE");
      if (m.Msg != 512 || m.WParam != IntPtr.Zero) {
        var point = System.Windows.Forms.Cursor.Position;
        Console.WriteLine("BACK " + m.Msg + " " + m.WParam.ToInt64() + " " + FixtureWindow.GetForegroundWindow()
          + " " + point.X + " " + point.Y);
      }
      m.Result = IntPtr.Zero;
      return;
    }
    base.WndProc(ref m);
  }
}

public sealed class FixtureWindow : Form {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hwnd, int command);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);

  [STAThread] static void Main(string[] args) {
    Application.EnableVisualStyles();
    bool foregroundOnly = args.Length > 1 && args[1] == "--foreground-only";
    if (!foregroundOnly) BackgroundReceiver.Start(args[0] + " Back");
    Application.Run(new FixtureWindow(args[0], foregroundOnly));
  }

  FixtureWindow(string title, bool foregroundOnly) {
    Text = title;
    StartPosition = FormStartPosition.CenterScreen;
    ClientSize = new System.Drawing.Size(480,210);
    TopMost = foregroundOnly;
    BackColor = System.Drawing.Color.FromArgb(25,49,52);
    ForeColor = System.Drawing.Color.White;
    Shown += delegate {
      if (foregroundOnly) {
        ShowWindow(Handle,5);
        Activate();
      }
      if (Environment.GetEnvironmentVariable("RMT_SANDBOX_FOCUS")=="1" && Environment.UserName=="WDAGUtilityAccount") {
        TopMost=true;
        SandboxFocus.Activate(Handle);
      }
      Console.WriteLine("READY " + (foregroundOnly ? IsWindowVisible(Handle) : Visible));
    };
    var timeout = DateTime.UtcNow.AddMinutes(2);
    var timer = new System.Windows.Forms.Timer { Interval = 80 };
    timer.Tick += delegate {
      if (DateTime.UtcNow >= timeout) Close();
      else if (GetForegroundWindow() == Handle) Console.WriteLine("ACTIVE");
    };
    timer.Start();
  }

  protected override void OnPaint(PaintEventArgs e) {
    base.OnPaint(e);
    TextRenderer.DrawText(e.Graphics,"RMT input test",Font,ClientRectangle,ForeColor,
      TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
  }
  protected override void OnKeyDown(KeyEventArgs e) {
    if (e.KeyCode == Keys.A) Console.WriteLine("KEY A");
    if (e.Control && e.KeyCode == Keys.B) Console.WriteLine("CTRL B");
    if (e.KeyCode == Keys.J || e.KeyCode == Keys.K) Console.WriteLine("DOWN " + e.KeyCode);
  }
  protected override void OnKeyUp(KeyEventArgs e) {
    if (e.KeyCode == Keys.J) Console.WriteLine("UP J");
  }
  protected override void OnKeyPress(KeyPressEventArgs e) {
    Console.WriteLine("CHAR " + (int)e.KeyChar);
  }
  protected override void OnMouseMove(MouseEventArgs e) {
    if (e.Button == MouseButtons.Left) Console.WriteLine("DRAG");
  }
  protected override void OnMouseDown(MouseEventArgs e) {
    if (e.Button == MouseButtons.Left) Console.WriteLine("CLICK");
  }
  protected override void OnMouseUp(MouseEventArgs e) {
    Console.WriteLine("UP " + e.Button);
  }
  protected override void OnMouseWheel(MouseEventArgs e) {
    Console.WriteLine("WHEEL " + e.Delta);
  }
}
