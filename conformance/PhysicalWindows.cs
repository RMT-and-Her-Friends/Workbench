// Interactive witness for the opt-in, private-desktop task-demo scenario.
// Only this focused form accepts F8 and left click. No hooks or input injection.
using System;
using System.IO;
using System.Drawing;
using System.Windows.Forms;
using System.Runtime.InteropServices;

sealed class PhysicalWindows : Form {
    [DllImport("user32")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("user32")] static extern uint GetDpiForWindow(IntPtr handle);
    readonly Label prompt = new Label();
    readonly Label info = new Label();
    readonly Button action = new Button();
    readonly Timer timer = new Timer();
    string display;
    int stage;
    string FileInRun(string name) { return Path.Combine(AppDomain.CurrentDomain.BaseDirectory, name); }
    void Record(string kind) {
        File.AppendAllText(FileInRun("observations.tsv"), DateTimeOffset.UtcNow.ToString("O") + "\t" + kind + "\t" + display + Environment.NewLine);
    }
    void RefreshDisplay() {
        Screen screen = Screen.FromControl(this);
        var current = String.Join("\t", Screen.AllScreens.Length.ToString(), screen.DeviceName,
            screen.Bounds.Size.ToString(), GetDpiForWindow(Handle).ToString());
        if (current == display) return;
        display = current;
        info.Text = String.Format("检测到 {0} 块屏幕    ·    当前窗口 {1} DPI    ·    仅响应本窗口内的 F8 和点击", Screen.AllScreens.Length, GetDpiForWindow(Handle));
        Record("display");
    }
    void Step(int next, string text, string label) {
        stage = next;
        prompt.Text = text;
        action.Text = label;
        action.Enabled = false;
    }
    PhysicalWindows() {
        Text = "若梦兔 · 实体键鼠与睡眠验收";
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.Dpi;
        AutoScaleDimensions = new SizeF(96,96);
        ClientSize = new Size(580,222);
        BackColor = Color.White;
        Font = new Font("Microsoft YaHei UI",10);
        KeyPreview = true;
        prompt.SetBounds(24,20,532,75);
        prompt.Font = new Font(Font.FontFamily,12);
        action.SetBounds(24,103,532,51);
        info.SetBounds(24,175,532,38);
        info.ForeColor = Color.DimGray;
        Controls.AddRange(new Control[]{prompt,action,info});
        Step(0,"两项任务已暂停。请按 F8，再用鼠标左键点击下方按钮。\n如有第二块屏幕，可先把本窗口拖过去。","确认休眠前的操作");
        KeyDown += delegate(object sender, KeyEventArgs e) {
            if (e.KeyCode != Keys.F8 || e.Modifiers != Keys.None || action.Enabled || (stage != 0 && stage != 3)) return;
            Record(stage == 0 ? "before-key" : "after-key");
            action.Enabled = true;
        };
        action.MouseClick += delegate(object sender, MouseEventArgs e) {
            if (e.Button != MouseButtons.Left) return;
            if (stage == 0) {
                Record("before-click");
                Step(1,"请保存手头工作，手动选择 Windows 开始菜单 → 电源 → 睡眠。\n等待电脑进入睡眠，再唤醒并回到这个窗口。","正在等待系统睡眠和唤醒通知");
            } else if (stage == 3) {
                Record("after-click");
                Step(4,"正在检查两个原任务，并让第一项恢复运行。","正在核对工作台的任务状态");
                File.WriteAllText(FileInRun("wake"),"");
            }
        };
        timer.Interval = 300;
        timer.Tick += delegate {
            RefreshDisplay();
            if (stage == 4 && File.Exists(FileInRun("resumed"))) {
                Record("verified");
                Step(5,"已确认第一项恢复进度，第二项仍暂停。\n工作台将自动验证停止和升级。此窗口即将关闭。","验证通过");
                timer.Interval = 4000;
            } else if (stage == 5 || File.Exists(FileInRun("failed"))) Close();
        };
        Shown += delegate { RefreshDisplay(); timer.Start(); };
        FormClosed += delegate { if (stage < 4) File.WriteAllText(FileInRun("cancel"),""); };
    }
    protected override void WndProc(ref Message message) {
        if (message.Msg == 0x218) { // WM_POWERBROADCAST
            int code = message.WParam.ToInt32();
            if (stage == 1 && code == 4) {
                Record("suspend");
                stage = 2;
            } else if (stage == 2 && (code == 18 || code == 7)) {
                Record("resume");
                Step(3,"已收到 Windows 唤醒通知。\n请再次按 F8，然后用鼠标左键点击下方按钮。","恢复第一项任务并核验");
            }
        }
        base.WndProc(ref message);
    }
    [STAThread] static void Main() {
        SetProcessDpiAwarenessContext(new IntPtr(-4));
        Application.EnableVisualStyles();
        Application.Run(new PhysicalWindows());
    }
}
