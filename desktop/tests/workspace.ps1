# Host tests use targeted messages. The separate Sandbox guest sends F6 inside its isolated desktop.
using namespace System.Windows.Automation
param([string]$Fixture,[switch]$Layout,[switch]$Schedule,[switch]$Transfer,[switch]$Quick,[switch]$Crash,[switch]$Picker,[switch]$Recorder,[switch]$Sandbox,[switch]$Focus,[switch]$Compose)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$desktop = Split-Path $PSScriptRoot
$root = Join-Path $desktop ("target\smoke-" + [guid]::NewGuid())
$exe = Join-Path $desktop 'target\debug\rmt-desktop.exe'

function Find-ProbeControl([string]$name, [ControlType]$type) {
    $deadline = [datetime]::UtcNow.AddSeconds(8)
    do {
        $process.Refresh()
        if ($process.HasExited) { throw 'Application exited early' }
        if ($process.MainWindowHandle -ne 0) {
            try { $window = [AutomationElement]::FromHandle($process.MainWindowHandle) }
            catch [ElementNotAvailableException] { Start-Sleep -Milliseconds 100; continue }
            if ($probeWindow) { $window = $probeWindow }
            $condition = [PropertyCondition]::new([AutomationElement]::NameProperty, $name)
            if ($type) {
                $condition = [AndCondition]::new($condition, [PropertyCondition]::new([AutomationElement]::ControlTypeProperty, $type))
            }
            $found = $window.FindFirst([TreeScope]::Descendants, $condition)
            if ($found) { return $found }
        }
        Start-Sleep -Milliseconds 100
    } while ([datetime]::UtcNow -lt $deadline)
    if ($Quick -or $Crash) {
        $nodes=$window.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)
        Write-Output "Missing $name in $($window.Current.Name) · $($nodes.Current.Name)" | Out-Host
    }
    throw "Missing control $name"
}

function Invoke-ProbeButton([string]$name) {
    $deadline=[datetime]::UtcNow.AddSeconds(2)
    do {
        $button = Find-ProbeControl $name ([ControlType]::Button)
        if ($button.Current.IsEnabled) { break }
        Start-Sleep -Milliseconds 50
    } while ([datetime]::UtcNow -lt $deadline)
    if (!$button.Current.IsEnabled) {throw "Disabled button $name"}
    try {Invoke-ProbeElement $button} catch {throw "Failed to invoke $name. $_"}
}
function Invoke-ProbeElement([AutomationElement]$button) {
    $pattern = $null
    if ($button.TryGetCurrentPattern([InvokePattern]::Pattern, [ref]$pattern)) { $pattern.Invoke() }
    elseif ($button.TryGetCurrentPattern([TogglePattern]::Pattern, [ref]$pattern)) { $pattern.Toggle() }
    elseif ($button.TryGetCurrentPattern([ExpandCollapsePattern]::Pattern, [ref]$pattern)) { $pattern.Expand() }
    else { throw "No action on $($button.Current.Name)" }
}

if ($Picker) {
    . (Join-Path $PSScriptRoot 'picker.ps1')
    return
}
if ($Transfer -or $Sandbox -or $Compose) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class ArchiveProbe {
 delegate bool Callback(IntPtr wnd,IntPtr arg);
 [DllImport("user32.dll")]static extern bool EnumChildWindows(IntPtr wnd,Callback cb,IntPtr arg);
 [DllImport("user32.dll")]static extern int GetDlgCtrlID(IntPtr wnd);
 [DllImport("user32.dll")]public static extern IntPtr GetDlgItem(IntPtr parent,int id);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern int GetClassName(IntPtr wnd,System.Text.StringBuilder cls,int len);
 public static IntPtr FileName(IntPtr parent) {
    IntPtr edit=IntPtr.Zero;
    EnumChildWindows(parent,(w,p)=>{
      var cls=new System.Text.StringBuilder(128);
      GetClassName(w,cls,128);
      if(cls.ToString()=="Edit"){
         if(GetDlgCtrlID(w)==1001||GetDlgCtrlID(w)==1148||GetDlgCtrlID(w)==1152)edit=w;
      }
      return true;
    },IntPtr.Zero);
    return edit;
 }
 [DllImport("user32.dll", CharSet=CharSet.Unicode)]
 public static extern IntPtr SendMessage(IntPtr window,uint message,IntPtr w,string text);
}
'@
}
function Set-ProbeArchive([string]$path) {
    $deadline = [datetime]::UtcNow.AddSeconds(8)
    $dialog = $null
    do {
        $condition = [AndCondition]::new(
            [PropertyCondition]::new([AutomationElement]::ProcessIdProperty,$process.Id),
            [PropertyCondition]::new([AutomationElement]::ClassNameProperty,'#32770'))
        $dialog = [AutomationElement]::RootElement.FindFirst([TreeScope]::Children,$condition)
        if ($dialog) {
            $field=[ArchiveProbe]::FileName([IntPtr]$dialog.Current.NativeWindowHandle)
            if ($field -and $field -ne [IntPtr]::Zero) {break}
        }
        Start-Sleep -Milliseconds 100
    } while ([datetime]::UtcNow -lt $deadline)
    if (!$field -or $field -eq [IntPtr]::Zero) {throw "Missing file name control for $path."}
    Start-Sleep -Milliseconds 450
    if (![ArchiveProbe]::SendMessage($field,12,[IntPtr]::Zero,$path).ToInt32()) {throw 'Unable to enter test archive path'}
    $submit=[ArchiveProbe]::GetDlgItem([IntPtr]$dialog.Current.NativeWindowHandle,1)
    if (!$submit.ToInt64()) {throw 'Missing submit button'}
    $null=[ArchiveProbe]::SendMessage($submit,245,[IntPtr]::Zero,$null)
    Start-Sleep -Milliseconds 450
}
if ($Sandbox) {
    . (Join-Path $PSScriptRoot 'sandbox-guest.ps1')
    return
}
if ($Layout) {
    Add-Type -AssemblyName System.Drawing
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class TestView {
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int w,int height,uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
}
'@
    function Save-ProbeView([int]$width,[int]$height,[string]$name) {
        $handle=$process.MainWindowHandle
        if (![TestView]::SetWindowPos($handle,0,0,0,$width,$height,22)) {throw 'Resize failed'}
        Start-Sleep -Milliseconds 480
        $bitmap=[System.Drawing.Bitmap]::new($width,$height)
        $g=[System.Drawing.Graphics]::FromImage($bitmap)
        $dc=$g.GetHdc()
        try {
            if (![TestView]::PrintWindow($handle,$dc,2)) {throw 'PrintWindow failed'}
        } finally { $g.ReleaseHdc($dc);$g.Dispose() }
        $bitmap.Save((Join-Path $root "$name.png"),[System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
    }
    $oldDpi=[TestView]::SetThreadDpiAwarenessContext(-4)
    $process=Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
    try {
        Invoke-ProbeButton '打开示例宏'
        Invoke-ProbeButton '指令库'
        Invoke-ProbeButton '等待'
        Invoke-ProbeButton '等待'
        Invoke-ProbeButton '撤销'
        Invoke-ProbeButton '重做'
        Invoke-ProbeButton '撤销'
        Save-ProbeView 1280 720 'dark'
        Invoke-ProbeButton '属性'
        Invoke-ProbeButton '浅色主题'
        Save-ProbeView 1600 900 'light'
        Invoke-ProbeButton '全局搜索'
        $null = Find-ProbeControl '全局搜索' ([ControlType]::Edit)
        Invoke-ProbeButton '关闭搜索'
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
    } finally {
        $null=[TestView]::SetThreadDpiAwarenessContext($oldDpi)
        if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
        Write-Output $root
    }
    return
}
if ($Fixture) {
    $root = Join-Path $desktop ("target\task-" + [guid]::Parse($Fixture))
    if ($Compose) {
        . (Join-Path $PSScriptRoot 'compose.ps1')
        return
    }
    if ($Focus) {
        $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
        try {
            if (Test-Path (Join-Path $root 'switch')) {
                $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                $null=New-Item -ItemType File -Path (Join-Path $root 'target')
                Start-Sleep -Seconds 5
                $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                Invoke-ProbeButton '关闭'
                if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
                return
            }
            Invoke-ProbeButton '试运行'
            if (Test-Path (Join-Path $root 'unfocused')) {
                Start-Sleep -Milliseconds 750
                $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                Invoke-ProbeButton '关闭'
                if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
                return
            }
            $null=Find-ProbeControl '等待目标窗口聚焦'
            Invoke-ProbeButton '暂停运行'
            $null=Find-ProbeControl '恢复运行' ([ControlType]::Button)
            $resume=Test-Path (Join-Path $root 'manual-first')
            if ($resume) {
                Invoke-ProbeButton '恢复运行'
                Start-Sleep -Milliseconds 550
                $null=Find-ProbeControl '暂停运行' ([ControlType]::Button)
                $null=Find-ProbeControl '等待目标窗口聚焦'
            }
            $stages=if ($resume) {'resume'} else {'target','other'}
            foreach ($stage in $stages) {
                $null=New-Item -ItemType File -Path (Join-Path $root $stage)
                $deadline=[datetime]::UtcNow.AddSeconds(4)
                while (!(Test-Path (Join-Path $root "$stage-ok"))) {
                    if ([datetime]::UtcNow -gt $deadline) {throw "Foreground timeout $stage"}
                    Start-Sleep -Milliseconds 25
                }
                if ($stage -eq 'target') {
                    $null=Find-ProbeControl '恢复运行' ([ControlType]::Button)
                    $window=[AutomationElement]::FromHandle($process.MainWindowHandle)
                    if ($window.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name -contains '等待目标窗口聚焦') {
                        throw 'Focus pause remained after target regained foreground'
                    }
                } elseif ($stage -eq 'other') {
                    $null=Find-ProbeControl '等待目标窗口聚焦'
                    Invoke-ProbeButton '停止'
                    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                } else {
                    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                }
            }
            Invoke-ProbeButton '关闭'
            if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        } finally {
            if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        return
    }
    if ($Recorder) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RecProbe {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls,string name);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int msg,int key,int pos);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
}
'@
        $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
        try {
            Invoke-ProbeButton '录制'
            $probeWindow=[AutomationElement]::FromHandle($process.MainWindowHandle)
            foreach ($step in 'pause','resize','switch','stop') {
                Invoke-ProbeButton '在目标窗口录制'
                $deadline=[datetime]::UtcNow.AddSeconds(4)
                do {
                    Start-Sleep -Milliseconds 50
                    $badge=[RecProbe]::FindWindow('BUTTON','● 若梦兔录制中 · 单击暂停')
                    $owner=0
                    $null=[RecProbe]::GetWindowThreadProcessId($badge,[ref]$owner)
                    $waiting=[RecProbe]::FindWindow('BUTTON','请切换至目标窗口 · 单击取消')
                    $waitingOwner=0
                    $null=[RecProbe]::GetWindowThreadProcessId($waiting,[ref]$waitingOwner)
                    if ($waitingOwner -eq $process.Id -and $step -eq 'stop') {
                        $badge=$waiting
                        $owner=$waitingOwner
                        break
                    }
                    if ($waitingOwner -eq $process.Id) { Set-Content -LiteralPath (Join-Path $root "focus-$step") -Value $step }
                } until (($owner -eq $process.Id -and [RecProbe]::IsWindowVisible($badge)) -or [datetime]::UtcNow -gt $deadline)
                if ($owner -ne $process.Id) {
                    Write-Output "Target $([RecProbe]::FindWindow('STATIC',"record-$Fixture")) foreground $([RecProbe]::GetForegroundWindow()) waiting $waiting active $badge"
                    $window=[AutomationElement]::FromHandle($process.MainWindowHandle)
                    $nodes=$window.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)
                    Write-Output ($nodes.Current.Name | Where-Object {$_ -match '窗口|录制|暂停|不能|错误|失败'})
                    throw "Missing recording indicator $step"
                }
                if ($step -ne 'stop' -and [RecProbe]::GetForegroundWindow() -ne [RecProbe]::FindWindow('STATIC',"record-$Fixture")) { throw 'Wrong foreground' }
                if ($step -eq 'pause') {
                    $null=[RecProbe]::PostMessage($badge,513,1,1)
                    $null=Find-ProbeControl '已暂停'
                } elseif ($step -in 'resize','switch') {
                    Set-Content -LiteralPath (Join-Path $root $step) -Value $step
                    $null=Find-ProbeControl '目标失焦或尺寸变化，已暂停'
                    if ($step -eq 'switch' -and [RecProbe]::GetForegroundWindow() -ne [RecProbe]::FindWindow('STATIC',"other-$Fixture")) {throw 'Wrong control window'}
                    if ($step -eq 'switch') {
                        Set-Content -LiteralPath (Join-Path $root 'back') -Value 'back'
                        Start-Sleep -Milliseconds 220
                        if ([RecProbe]::GetForegroundWindow() -ne [RecProbe]::FindWindow('STATIC',"record-$Fixture")) {throw 'Receiver did not regain focus'}
                        $null=Find-ProbeControl '在目标窗口录制' ([ControlType]::Button)
                    }
                } else {
                    Write-Output $(if ($badge -eq $waiting) {'Emergency during focus wait'} else {'Emergency during capture'})
                    Invoke-ProbeButton '急停'
                    $null=Find-ProbeControl '恢复自动触发' ([ControlType]::Button)
                    $null=Find-ProbeControl '保留轨迹' ([ControlType]::Button)
                }
                if ([RecProbe]::IsWindowVisible($badge)) {throw 'Indicator remained visible'}
            }
            Invoke-ProbeButton '丢弃'
            $null=Find-ProbeControl '试运行' ([ControlType]::Button)
            Invoke-ProbeButton '关闭'
            if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        } finally {
            if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        return
    }
    if ($Crash) {
        foreach ($stage in 'before','after'){
            $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
            try {
                if ($stage -eq 'before'){
                    $null=Find-ProbeControl '停止' ([ControlType]::Button)
                    if (Test-Path (Join-Path $root 'hold')) {
                        $deadline=[datetime]::UtcNow.AddSeconds(5)
                        while (!(Test-Path (Join-Path $root 'received'))) {
                            if ([datetime]::UtcNow -gt $deadline) {throw 'Test receiver did not observe H down'}
                            Start-Sleep -Milliseconds 25
                        }
                    }
                    Start-Sleep -Milliseconds 350
                    $process.Kill()
                }else{
                    $null=Find-ProbeControl '上次运行意外中断，自动触发已暂停。无法确认输入是否已释放，请检查按键和目标窗口后再恢复。'
                    $null=Find-ProbeControl '恢复自动触发' ([ControlType]::Button)
                    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                    Invoke-ProbeButton '运行记录'
                    $window=[AutomationElement]::FromHandle($process.MainWindowHandle)
                    $buttons=[PropertyCondition]::new([AutomationElement]::ControlTypeProperty,[ControlType]::Button)
                    $deadline=[datetime]::UtcNow.AddSeconds(4)
                    do {
                        $row=$window.FindAll([TreeScope]::Descendants,$buttons) | Where-Object { $_.Current.Name -match '中断\s*$' } | Select-Object -First 1
                        if (!$row) {Start-Sleep -Milliseconds 100}
                    } until ($row -or [datetime]::UtcNow -gt $deadline)
                    if (!$row) {throw 'Missing interrupted run'}
                    Invoke-ProbeElement $row
                    $null=Find-ProbeControl '运行意外中断，无法确认输入是否已释放。请检查目标窗口和按键状态。'
                    Invoke-ProbeButton '工具'
                    Invoke-ProbeButton '检查数据与设备'
                    $null=Find-ProbeControl 'SQLite 检查 ok · 历史中断 1 次'
                    $window=[AutomationElement]::FromHandle($process.MainWindowHandle)
                    $window.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name | Where-Object { $_ -like '屏幕缩放*' }
                    Invoke-ProbeButton '关闭'
                }
                if (!$process.WaitForExit(5000)) { throw 'Process still running' }
            } finally {
                if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
                $process.Dispose()
            }
        }
        return
    }
    if ($Quick) {
        $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
        try {
            Invoke-ProbeButton '快捷操作'
            $main = [AutomationElement]::FromHandle($process.MainWindowHandle)
            Invoke-ProbeButton '打开轮盘'
            $deadline=[datetime]::UtcNow.AddSeconds(5)
            do {
                $wins = [AutomationElement]::RootElement.FindAll([TreeScope]::Children,[PropertyCondition]::new([AutomationElement]::ProcessIdProperty,$process.Id))
                $mini = $wins | Where-Object { $_.Current.NativeWindowHandle -ne $main.Current.NativeWindowHandle -and $_.Current.Name -like '*快捷操作*' } | Select-Object -First 1
                if ($mini) {break}
                Start-Sleep -Milliseconds 100
            } while ([datetime]::UtcNow -lt $deadline)
            if (!$mini) {throw 'Missing quick window'}
            $probeWindow=$mini
            Invoke-ProbeButton '等待示例'
            $null=Find-ProbeControl '停止实例' ([ControlType]::Button)
            $probeWindow=$main
            Invoke-ProbeButton '浮窗'
            Invoke-ProbeButton '打开浮窗'
            $probeWindow=$mini
            Invoke-ProbeButton '暂停'
            $null=Find-ProbeControl '恢复' ([ControlType]::Button)
            $probeWindow=$main
            Invoke-ProbeButton '灵动岛'
            Invoke-ProbeButton '最小化'
            $probeWindow=$mini
            Invoke-ProbeButton '恢复'
            Invoke-ProbeButton '停止实例'
            $null=Find-ProbeControl '暂无运行实例'
            $phrase=Find-ProbeControl '字串触发' ([ControlType]::Edit)
            $phrase.GetCurrentPattern([ValuePattern]::Pattern).SetValue('开始')
            Invoke-ProbeButton '触发'
            Invoke-ProbeButton '停止实例'
            $null=Find-ProbeControl '暂无运行实例'
            $probeWindow=$main
            $main.GetCurrentPattern([WindowPattern]::Pattern).SetWindowVisualState([WindowVisualState]::Normal)
            Invoke-ProbeButton '关闭'
            if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        } finally {
            if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        return
    }
    if ($Transfer) {
        $file = Join-Path $root 'export.rmtp'
        $backup = Join-Path $root 'backup.rmtb'
        foreach ($name in 'source','destination') {
            $folder = Join-Path $root $name
            $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$folder`"" -WindowStyle Hidden -PassThru
            try {
                if ($name -eq 'source') {
                    $null=Find-ProbeControl '导入方案' ([ControlType]::Button)
                    Start-Sleep -Milliseconds 250
                    Invoke-ProbeButton '导出 2 项'
                    Set-ProbeArchive $file
                    Invoke-ProbeButton '备份与恢复'
                    Invoke-ProbeButton '创建备份'
                    Set-ProbeArchive $backup
                } else {
                    Invoke-ProbeButton '导入方案'
                    Set-ProbeArchive $file
                    Invoke-ProbeButton '导入副本'
                    $null = Find-ProbeControl '已导入 2 项'
                    Invoke-ProbeButton '补给测试'
                    Invoke-ProbeButton '运行设置'
                    $search=Find-ProbeControl '搜索目标窗口' ([ControlType]::Edit)
                    $search.GetCurrentPattern([ValuePattern]::Pattern).SetValue("port-$Fixture")
                    Invoke-ProbeButton '绑定唯一匹配窗口'
                    Invoke-ProbeButton '触发'
                    Invoke-ProbeButton '启用自动触发'
                    Invoke-ProbeButton 'F6'
                    Invoke-ProbeButton '测试触发'
                    $null=Find-ProbeControl '停止' ([ControlType]::Button)
                    Invoke-ProbeButton '测试触发'
                    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
                    $null=Find-ProbeControl '测试触发' ([ControlType]::Button)
                    $window=[AutomationElement]::FromHandle($process.MainWindowHandle)
                    $deadline=[datetime]::UtcNow.AddSeconds(3)
                    do {
                        $labels=$window.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name
                        if (($labels -like '*补给测试 · 跳过 · 此宏正在运行') -and ($labels -like '*补给测试 · 运行完成')) {break}
                        Start-Sleep -Milliseconds 100
                    } while ([datetime]::UtcNow -lt $deadline)
                    if (!($labels -like '*补给测试 · 跳过 · 此宏正在运行') -or !($labels -like '*补给测试 · 运行完成')) {throw "Missing test feedback: $labels"}
                    python -I -B -X utf8 (Join-Path $PSScriptRoot 'transfer.py') --verify $Fixture
                    if ($LASTEXITCODE -ne 0) {throw 'Imported macro did not run as expected'}
                    Invoke-ProbeButton '导入导出'
                    Invoke-ProbeButton '备份与恢复'
                    Invoke-ProbeButton '选择备份'
                    Set-ProbeArchive $backup
                    Invoke-ProbeButton '确认替换当前库'
                    $null = Find-ProbeControl '恢复自动触发'
                }
                Invoke-ProbeButton '关闭'
                if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
            } finally {
                if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
                $process.Dispose()
            }
        }
        return
    }
    if ($Schedule) {
        foreach ($round in 1..2) {
            $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
            try {
                Invoke-ProbeButton '触发管理'
                $null = Find-ProbeControl '添加规则'
                Start-Sleep -Milliseconds 1350
                Invoke-ProbeButton '暂停自动触发'
                $null = Find-ProbeControl '恢复自动触发'
                Invoke-ProbeButton '手动测试'
                Invoke-ProbeButton '试运行'
                Start-Sleep -Milliseconds 1350
                Invoke-ProbeButton '恢复自动触发'
                Start-Sleep -Milliseconds 200
                Invoke-ProbeButton '关闭'
                if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
            } finally {
                if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
                $process.Dispose()
            }
        }
        return
    }
    $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
    try {
        $null = Find-ProbeControl '补给测试' ([ControlType]::Button)
        Invoke-ProbeButton '试运行'
        $null = Find-ProbeControl '停止' ([ControlType]::Button)
        Invoke-ProbeButton '暂停运行'
        $null = Find-ProbeControl '恢复运行' ([ControlType]::Button)
        Start-Sleep -Milliseconds 450
        Invoke-ProbeButton '恢复运行'
        $null = Find-ProbeControl '试运行' ([ControlType]::Button)
        Invoke-ProbeButton '调试'
        $null = Find-ProbeControl '变量快照'
        Invoke-ProbeButton '固定关注'
        Invoke-ProbeButton '单步'
        Start-Sleep -Milliseconds 660
        Invoke-ProbeButton '继续'
        Start-Sleep -Milliseconds 300
        Invoke-ProbeButton '停止'
        $null = Find-ProbeControl '试运行' ([ControlType]::Button)
        $field = Find-ProbeControl '指令参数' ([ControlType]::Edit)
        $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue('4')
        Invoke-ProbeButton '运行记录'
        $deadline = [datetime]::UtcNow.AddSeconds(3)
        do {
            $window = [AutomationElement]::FromHandle($process.MainWindowHandle)
            $buttons = $window.FindAll([TreeScope]::Descendants, [PropertyCondition]::new([AutomationElement]::ControlTypeProperty, [ControlType]::Button))
            $record = $buttons | Where-Object { $_.Current.Name -like '*执行完成*' } | Select-Object -First 1
            if ($record) {break}
            Start-Sleep -Milliseconds 100
        } while ([datetime]::UtcNow -lt $deadline)
        if (!$record) {throw "Missing run record. Found $($buttons.Current.Name)"}
        Invoke-ProbeElement $record
        $null = Find-ProbeControl '补给测试 · 执行时版本'
        $null = Find-ProbeControl '编辑'
        Invoke-ProbeButton '流程测试'
        $null=Find-ProbeControl '调试' ([ControlType]::Button)
        Invoke-ProbeButton '试运行'
        $null = Find-ProbeControl '停止' ([ControlType]::Button)
        $null = Find-ProbeControl '试运行' ([ControlType]::Button)
        Start-Sleep -Milliseconds 250
        Invoke-ProbeButton '急停测试'
        Invoke-ProbeButton '试运行'
        $null = Find-ProbeControl '停止' ([ControlType]::Button)
        Invoke-ProbeButton '急停'
        $null = Find-ProbeControl '恢复自动触发' ([ControlType]::Button)
        $null = Find-ProbeControl '试运行' ([ControlType]::Button)
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) { throw 'Window did not close' }
    } finally {
        if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
    return
}
foreach ($round in 1..4) {
    $process = Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
    try {
        $null = Find-ProbeControl '已保存'
        if ($round -eq 4) {
            $null = Find-ProbeControl '默认保留鼠标轨迹' ([ControlType]::Button)
            Invoke-ProbeButton '关闭'
            if (!$process.WaitForExit(5000)) {throw 'Settings window did not close'}
            continue
        }
        if ($round -eq 1) {
            Invoke-ProbeButton '新建宏'
            $field = Find-ProbeControl '宏名称' ([ControlType]::Edit)
            $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue('恢复测试')
            Invoke-ProbeButton '创建'
            Invoke-ProbeButton '指令库'
            Invoke-ProbeButton '等待'
            Invoke-ProbeButton '属性'
            Invoke-ProbeButton '录制'
            Invoke-ProbeButton '开始录制'
            $null = Find-ProbeControl '暂停录制' ([ControlType]::Button)
            Invoke-ProbeButton '急停'
            $null = Find-ProbeControl '恢复自动触发' ([ControlType]::Button)
            $null = Find-ProbeControl '保留轨迹' ([ControlType]::Button)
            Invoke-ProbeButton '丢弃'
            Invoke-ProbeButton '恢复自动触发'
        }
        $value = (Find-ProbeControl '指令参数' ([ControlType]::Edit)).GetCurrentPattern([ValuePattern]::Pattern).Current.Value
        if ($round -lt 3 -and $value -ne '500') { throw 'Wrong restored parameter' }
        $null = Find-ProbeControl '恢复测试' ([ControlType]::Button)
        if ($round -eq 2) {
            Invoke-ProbeButton '试运行'
            $null = Find-ProbeControl '停止' ([ControlType]::Button)
            Invoke-ProbeButton '停止'
            $null = Find-ProbeControl '试运行' ([ControlType]::Button)
            Invoke-ProbeButton '急停'
            $null = Find-ProbeControl '恢复自动触发' ([ControlType]::Button)
            $field = Find-ProbeControl '指令参数' ([ControlType]::Edit)
            $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue('-2')
        }
        if ($round -eq 3) {
            if ($value -ne '-2') {throw 'Invalid draft was lost'}
            if ((Find-ProbeControl '试运行' ([ControlType]::Button)).Current.IsEnabled) {throw 'Invalid draft is runnable'}
            Invoke-ProbeButton '恢复上次有效指令'
            $limit = [DateTime]::UtcNow.AddSeconds(5)
            do {
                Start-Sleep -Milliseconds 100
                $restored = (Find-ProbeControl '指令参数' ([ControlType]::Edit)).GetCurrentPattern([ValuePattern]::Pattern).Current.Value
                $canRun = (Find-ProbeControl '试运行' ([ControlType]::Button)).Current.IsEnabled
            } until (($restored -eq '500' -and $canRun) -or [DateTime]::UtcNow -gt $limit)
            if ($restored -ne '500' -or !$canRun) {throw 'Last valid instructions could not be restored'}
            Invoke-ProbeButton '撤销'
            $null = Find-ProbeControl '恢复上次有效指令' ([ControlType]::Button)
            if ((Find-ProbeControl '指令参数' ([ControlType]::Edit)).GetCurrentPattern([ValuePattern]::Pattern).Current.Value -ne '-2') {throw 'Draft undo failed'}
            Invoke-ProbeButton '重做'
            Start-Sleep -Milliseconds 200
            if ((Find-ProbeControl '指令参数' ([ControlType]::Edit)).GetCurrentPattern([ValuePattern]::Pattern).Current.Value -ne '500') {throw 'Draft redo failed'}
            Invoke-ProbeButton '恢复自动触发'
            Invoke-ProbeButton '设置'
            Invoke-ProbeButton '默认省略鼠标轨迹'
            $null = Find-ProbeControl '默认保留鼠标轨迹' ([ControlType]::Button)
        }
        $null = Find-ProbeControl '已保存'
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) { throw 'Window did not close' }
    } finally {
        if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
}
Write-Output "Verified workspace in $root"
