using namespace System.Windows.Automation
function Set-ComposeText([string]$name,[string]$value) {
    Start-Sleep -Milliseconds 200
    $field=Find-ProbeControl $name ([ControlType]::Edit)
    if ($name -eq '指令参数') {
        $params=$win.FindAll([TreeScope]::Descendants,[PropertyCondition]::new([AutomationElement]::NameProperty,$name))
        $field=$params[$params.Count-1]
    }
    $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue($value)
    Start-Sleep -Milliseconds 150
}
$process=Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
try {
    if (Test-Path (Join-Path $root 'variables')) {
        Invoke-ProbeButton '变量'
        Set-ComposeText '变量名' '单次延时'
        (Find-ProbeControl '初始值' ([ControlType]::Edit)).SetFocus()
        foreach ($action in '撤销','重做') {
            Invoke-ProbeButton $action
            Start-Sleep -Milliseconds 180
            $value=(Find-ProbeControl '变量名' ([ControlType]::Edit)).GetCurrentPattern([ValuePattern]::Pattern).Current.Value
            $expected=if ($action -eq '撤销') {'基础延时'} else {'单次延时'}
            if ($value -ne $expected) {throw "$action failed: $value"}
        }
        Invoke-ProbeButton '调用测试'
        Invoke-ProbeButton '试运行'
        $null=Find-ProbeControl '停止' ([ControlType]::Button)
        $null=Find-ProbeControl '试运行' ([ControlType]::Button)
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        return
    }
    if (Test-Path (Join-Path $root 'folders')) {
        Invoke-ProbeButton '新建文件夹'
        Set-ComposeText '文件夹名称' '临时分组'
        Invoke-ProbeButton '创建'
        foreach ($name in '任务甲','任务乙') {
            Invoke-ProbeButton '新建宏'
            Set-ComposeText '宏名称' $name
            Invoke-ProbeButton '创建'
            $null=Find-ProbeControl '指令库' ([ControlType]::Button)
            if ($name -eq '任务甲') {
                Invoke-ProbeButton '触发'
                Invoke-ProbeButton '添加规则'
                $null=Find-ProbeControl 'F6' ([ControlType]::Button)
            }
            Invoke-ProbeButton '临时分组'
        }
        Invoke-ProbeButton '全选'
        Invoke-ProbeButton '移动'
        $null=Find-ProbeControl '继承的设置值不变'
        Invoke-ProbeButton '确认移动'
        Invoke-ProbeButton '打开位置'
        Set-ComposeText '搜索当前文件夹' '任务'
        Invoke-ProbeButton '全选结果'
        Invoke-ProbeButton '删除'
        Invoke-ProbeButton '移入回收站 · 2 项'
        Invoke-ProbeButton '回收站'
        Invoke-ProbeButton '恢复 2 项'
        Invoke-ProbeButton '打开位置'
        $null=Find-ProbeControl 'F6 · 已停用' ([ControlType]::Text)
        $null=Find-ProbeControl '已保存'
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        return
    }
    if (Test-Path (Join-Path $root 'paste')) {
        Invoke-ProbeButton '打开示例宏'
        Invoke-ProbeButton '01'
        Invoke-ProbeButton '01'
        Invoke-ProbeButton '复制指令'
        Invoke-ProbeButton '新建宏'
        Set-ComposeText '宏名称' '粘贴测试'
        Invoke-ProbeButton '创建'
        Invoke-ProbeButton '粘贴'
        $null=Find-ProbeControl '500' ([ControlType]::Text)
        Invoke-ProbeButton '撤销'
        Start-Sleep -Milliseconds 200
        if ((Find-ProbeControl '试运行' ([ControlType]::Button)).Current.IsEnabled) {throw 'Undo did not restore the empty macro'}
        Invoke-ProbeButton '变量'
        $null=Find-ProbeControl '＋ 新建变量'
        $win=[AutomationElement]::FromHandle($process.MainWindowHandle)
        if ($win.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name -contains '变量名') {throw 'Undo left imported variable'}
        $null=Find-ProbeControl '已保存'
        Invoke-ProbeButton '重做'
        $null=Find-ProbeControl '500' ([ControlType]::Text)
        $null=Find-ProbeControl '已保存'
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        return
    }
    Invoke-ProbeButton '新建宏'
    Set-ComposeText '宏名称' '补给测试'
    Invoke-ProbeButton '创建'
    Invoke-ProbeButton '运行设置'
    Set-ComposeText '搜索目标窗口' "compose-$Fixture"
    Invoke-ProbeButton '绑定唯一匹配窗口'
    Set-ComposeText '启动延迟（毫秒）' '200'
    $win=[AutomationElement]::FromHandle($process.MainWindowHandle)
    $edits=$win.FindAll([TreeScope]::Descendants,[PropertyCondition]::new([AutomationElement]::NameProperty,'编辑'))
    Invoke-ProbeElement $edits[$edits.Count-1]
    if (Test-Path (Join-Path $root 'record')) {
        Invoke-ProbeButton '录制'
        Invoke-ProbeButton '采集区'
        Invoke-ProbeButton '开始录制'
        $null=Find-ProbeControl '暂停录制' ([ControlType]::Button)
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class SurfaceProbe {
    delegate bool Callback(IntPtr h,IntPtr arg);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr root,Callback cb,IntPtr arg);
    [DllImport("user32.dll")] static extern int GetClassName(IntPtr h,System.Text.StringBuilder s,int n);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h,int msg,int key,int data);
    public static void Sample(IntPtr root) {
        IntPtr surface=IntPtr.Zero;
        EnumChildWindows(root,(h,arg)=>{
            var s=new System.Text.StringBuilder(100);
            GetClassName(h,s,s.Capacity);
            if(s.ToString()=="Chrome_RenderWidgetHostHWND") surface=h;
            return true;
        },IntPtr.Zero);
        if(surface==IntPtr.Zero)throw new Exception("No editor surface");
        for(int i=0;i<2;i++){
            PostMessage(surface,256,70,0x210001);
            System.Threading.Thread.Sleep(75);
            PostMessage(surface,257,70,unchecked((int)0xc0210001));
            System.Threading.Thread.Sleep(180);
        }
        PostMessage(surface,256,27,0x010001);
        PostMessage(surface,257,27,unchecked((int)0xc0010001));
    }
}
'@
        [SurfaceProbe]::Sample($process.MainWindowHandle)
        $null=Find-ProbeControl '继续录制' ([ControlType]::Button)
        $null=Find-ProbeControl '插入到宏末尾'
        Invoke-ProbeButton '整理'
        Invoke-ProbeButton '插入 3 步'
        Invoke-ProbeButton '撤销'
        $null=Find-ProbeControl '重做' ([ControlType]::Button)
        if ((Find-ProbeControl '试运行' ([ControlType]::Button)).Current.IsEnabled) {throw 'Undo left recorded steps'}
        Invoke-ProbeButton '重做'
        $null=Find-ProbeControl '03' ([ControlType]::Button)
        $fields=$win.FindAll([TreeScope]::Descendants,[PropertyCondition]::new([AutomationElement]::NameProperty,'指令参数'))
        $fields[1].GetCurrentPattern([ValuePattern]::Pattern).SetValue('250')
        $null=Find-ProbeControl '已保存'
        Invoke-ProbeButton '试运行'
        $null=Find-ProbeControl '停止' ([ControlType]::Button)
        $null=Find-ProbeControl '试运行' ([ControlType]::Button)
        Invoke-ProbeButton '关闭'
        if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
        return
    }
    Invoke-ProbeButton '变量'
    Invoke-ProbeButton '＋ 新建变量'
    Set-ComposeText '变量名' '基础延时'
    Set-ComposeText '初始值' '250'
    Invoke-ProbeButton '变量'
    Invoke-ProbeButton '指令库'
    Invoke-ProbeButton '次数循环'
    Invoke-ProbeButton '属性'
    Start-Sleep -Milliseconds 400
    Invoke-ProbeButton '循环内添加'
    Set-ComposeText '快速添加' '按下按键'
    Invoke-ProbeButton '按下按键'
    Start-Sleep -Milliseconds 250
    Invoke-ProbeButton '指令库'
    Invoke-ProbeButton '等待'
    Start-Sleep -Milliseconds 250
    Invoke-ProbeButton '属性'
    Start-Sleep -Milliseconds 200
    Set-ComposeText '指令参数' '=$基础延时 * 2'
    $null=Find-ProbeControl '500' ([ControlType]::Text)
    $null=Find-ProbeControl '已保存'
    Invoke-ProbeButton '触发'
    Invoke-ProbeButton '添加规则'
    Invoke-ProbeButton '已停用'
    $null=Find-ProbeControl '已保存'
    Invoke-ProbeButton 'F6'
    Invoke-ProbeButton '测试触发'
    $null=Find-ProbeControl '停止' ([ControlType]::Button)
    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
    Invoke-ProbeElement $edits[$edits.Count-1]
    Invoke-ProbeButton '03'
    Invoke-ProbeButton '调试'
    $null=Find-ProbeControl '变量快照'
    Invoke-ProbeButton '单步'
    Start-Sleep -Milliseconds 750
    Invoke-ProbeButton '继续'
    Start-Sleep -Milliseconds 350
    Invoke-ProbeButton '继续'
    Start-Sleep -Milliseconds 750
    Invoke-ProbeButton '继续'
    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
    Invoke-ProbeButton '03'
    Invoke-ProbeButton '试运行'
    Invoke-ProbeButton '停止'
    $null=Find-ProbeControl '试运行' ([ControlType]::Button)
    Invoke-ProbeButton '关闭'
    if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
    $process.Dispose()
    $process=Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
    $null=Find-ProbeControl '500' ([ControlType]::Text)
    Invoke-ProbeButton '运行记录'
    $null=Find-ProbeControl '按结果筛选'
    Invoke-ProbeButton '文件'
    Invoke-ProbeButton '导入导出与备份'
    Invoke-ProbeButton '导出 1 项'
    Set-ProbeArchive (Join-Path $root 'supply.rmtp')
    Start-Sleep -Milliseconds 350
    Invoke-ProbeButton '关闭'
    if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
} catch {
    $win=[AutomationElement]::FromHandle($process.MainWindowHandle)
    Write-Output ($win.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name -join ' | ')
    throw
} finally {
    if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
    $process.Dispose()
}
