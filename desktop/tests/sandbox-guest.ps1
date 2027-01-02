# Run only through workspace.ps1 -Sandbox in the isolated offline guest.
using namespace System.Windows.Automation
if ($env:USERNAME -ne 'WDAGUtilityAccount' -or $PSScriptRoot -ne 'C:\Probe' -or !(Test-Path C:\Results)) {throw 'Expected temporary Windows Sandbox'}
$library=Join-Path $env:LOCALAPPDATA 'com.rmtfriends.workbench.desktop'
$database=Join-Path $library 'library.sqlite3'
if (Test-Path $database) {throw 'Default library is not empty'}
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Windows.Forms;
using System.Threading;
using System.Runtime.InteropServices;
using System.Diagnostics;
using System.Collections.Generic;
public class TestClient:Form {
 public static readonly List<string> keys=new List<string>();
 public static readonly Stopwatch clock=new Stopwatch();
 public static IntPtr primary;
 public static IntPtr control;
 [DllImport("user32.dll")] static extern void keybd_event(byte k,byte scan,uint flags,UIntPtr extra);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int n);
 [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
 [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
 public static void Fire(){
   if(Environment.UserName!="WDAGUtilityAccount" || primary==IntPtr.Zero) throw new Exception("Missing sandbox test window");
   for(int i=0;i<20 && GetForegroundWindow()!=primary;i++){
     SetForegroundWindow(primary);
     Thread.Sleep(150);
     if(GetForegroundWindow()!=primary){
       Cursor.Position=new Point(100,200);
       if(WindowFromPoint(Cursor.Position)==primary){
         mouse_event(2,0,0,0,UIntPtr.Zero);
         mouse_event(4,0,0,0,UIntPtr.Zero);
         Thread.Sleep(100);
       }
     }
   }
   if(GetForegroundWindow()!=primary) throw new Exception("Test window not in foreground");
   clock.Restart();
   keybd_event(117,0,0,UIntPtr.Zero);
   try {Thread.Sleep(120);} finally {keybd_event(117,0,2,UIntPtr.Zero);}
 }
 public static void Start(bool first){
   var thread=new Thread(()=>{
     var f=new TestClient{ Text=first?"RmtOfflineTarget":"RmtOfflineControl",StartPosition=FormStartPosition.Manual,
                            Location=new Point(first?20:360,120),ClientSize=new Size(300,200)};
     f.Shown+=delegate{if(first)primary=f.Handle; else control=f.Handle;};
     Application.Run(f);
   });
   thread.SetApartmentState(ApartmentState.STA);thread.IsBackground=true;thread.Start();
 }
 protected override void WndProc(ref Message m){
   if((m.Msg==256 || m.Msg==257) && (int)m.WParam==70){
     lock(keys){ keys.Add(Text+":"+m.Msg+":"+clock.ElapsedMilliseconds); }
   }
   base.WndProc(ref m);
 }
}
'@
[TestClient]::Start($true)
[TestClient]::Start($false)
$exe=Join-Path $env:TEMP 'rmt-desktop.exe'
Copy-Item C:\Probe\rmt-desktop.exe $exe
Copy-Item C:\Probe\export.rmtp "$env:TEMP\export.rmtp"
$process=Start-Process -FilePath $exe -PassThru -WindowStyle Hidden
try {
    Write-Output "Started $($process.Id) in empty default library"
    Invoke-ProbeButton '导入方案或恢复备份'
    Invoke-ProbeButton '导入方案'
    Set-ProbeArchive "$env:TEMP\export.rmtp"
    $null=Find-ProbeControl '允许导入副本按原有启用状态自动触发' ([ControlType]::CheckBox)
    Invoke-ProbeButton '导入副本'
    $null=Find-ProbeControl '已导入 2 项'
    Invoke-ProbeButton '补给测试'
    Invoke-ProbeButton '运行设置'
    for ($attempt=0;;$attempt++) {
        try {
            $search=Find-ProbeControl '搜索目标窗口' ([ControlType]::Edit)
            $search.GetCurrentPattern([ValuePattern]::Pattern).SetValue("RmtOfflineTarget")
            break
        } catch [ElementNotAvailableException] {
            if ($attempt -ge 3) {throw}
            Start-Sleep -Milliseconds 250
        }
    }
    Invoke-ProbeButton '绑定唯一匹配窗口'
    Invoke-ProbeButton '触发'
    $null=Find-ProbeControl '启用自动触发' ([ControlType]::Button)
    $null=Find-ProbeControl '已保存'
    Write-Output 'Imported disabled and rebound'
    $main=$process.MainWindowHandle
    foreach($enabled in $false,$true){
        if ($enabled) {
            Invoke-ProbeButton '启用自动触发'
            $null=Find-ProbeControl '停用自动触发' ([ControlType]::Button)
            $null=Find-ProbeControl '已保存'
        }
        $null=[TestClient]::ShowWindow($main,6)
        Start-Sleep -Milliseconds 450
        if (![TestClient]::IsIconic($main)) {throw 'Not minimized'}
        [TestClient]::Fire()
        Start-Sleep -Milliseconds $(if ($enabled) {3500} else {950})
        Write-Output "Enabled=$enabled / $([TestClient]::keys -join ',')"
        if (!$enabled -and [TestClient]::keys.Count) { throw 'Disabled macro fired' }
        $null=[TestClient]::ShowWindow($main,9)
        Start-Sleep -Milliseconds 400
    }
    if ([TestClient]::keys.Count -ne 6) {throw 'Expected six target events'}
    [TestClient]::keys | Set-Content C:\Results\keys.txt -Encoding UTF8
    Invoke-ProbeButton '关闭'
    if (!$process.WaitForExit(5000)) {throw 'App did not exit'}
    Copy-Item $database C:\Results\library.sqlite3
    $process=Start-Process -FilePath $exe -PassThru -WindowStyle Hidden
    $null=Find-ProbeControl '补给测试' ([ControlType]::Button)
    Invoke-ProbeButton '运行记录'
    $null=Find-ProbeControl '已保存'
    Invoke-ProbeButton '导入导出'
    Invoke-ProbeButton '导入方案'
    Set-ProbeArchive "$env:TEMP\export.rmtp"
    $null=Find-ProbeControl '补给测试_2 · 按键占用 F6'
    $null=Find-ProbeControl '补给测试_2 · 需重新绑定目标'
    $box=Find-ProbeControl '允许导入副本按原有启用状态自动触发' ([ControlType]::CheckBox)
    $toggle=$box.GetCurrentPattern([TogglePattern]::Pattern)
    if ($toggle.Current.ToggleState -ne [ToggleState]::Off) {throw 'Unexpected enabled default'}
    $toggle.Toggle()
    Start-Sleep -Milliseconds 300
    Invoke-ProbeButton '导入副本'
    $null=Find-ProbeControl '已导入 2 项'
    Invoke-ProbeButton '关闭'
    if (!$process.WaitForExit(5000)) {throw 'App did not exit on reopen'}
    Copy-Item $database C:\Results\optin.sqlite3
    Copy-Item "$library\resources\*.png" C:\Results
    Write-Output 'Verified default restart and history view'
} catch {
    $process.Refresh()
    if ($process.HasExited) {Write-Output "Exit: $($process.ExitCode)"}
    elseif ($process.MainWindowHandle -ne 0) {
        $w=[AutomationElement]::FromHandle($process.MainWindowHandle)
        $a=$w.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)
        Write-Output ($a.Current.Name -join ' | ')
    }
    throw
} finally {
    if (!$process.HasExited){$process.Kill();$process.WaitForExit()}
    $process.Dispose()
}
