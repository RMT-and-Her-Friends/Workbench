# Invoked by workspace.ps1 -Picker. Messages are only sent to this test's picker.
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PickProbe {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls,string name);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int message,int key,int pos);
}
'@
function Send-PickEvent([int]$message,[int]$key=0,[int]$x=0,[int]$y=0){
    $owner=0
    $null=[PickProbe]::GetWindowThreadProcessId($overlay,[ref]$owner)
    if ($owner -ne $process.Id) { throw 'Wrong picker process' }
    $pixel=(($y-[PickProbe]::GetSystemMetrics(77)) -shl 16) -bor (($x-[PickProbe]::GetSystemMetrics(76)) -band 65535)
    if (![PickProbe]::PostMessage($overlay,$message,$key,$pixel)) {throw 'Picker message failed'}
}
function Open-TestPicker([string]$label){
    Invoke-ProbeButton $label
    $limit=[datetime]::UtcNow.AddSeconds(6)
    do {
        Start-Sleep -Milliseconds 40
        $h=[PickProbe]::FindWindow('STATIC','若梦兔 · 桌面拾取')
    } until (($h -and [PickProbe]::IsWindowVisible($h)) -or [datetime]::UtcNow -gt $limit)
    if (!$h -or [PickProbe]::IsWindowVisible($main)) { throw "Failed to hide main for $label" }
    Start-Sleep -Milliseconds 140
    return $h
}
$oldDpi=[PickProbe]::SetThreadDpiAwarenessContext(-4)
$process=Start-Process -FilePath $exe -ArgumentList "--portable `"$root`"" -WindowStyle Hidden -PassThru
try {
    Invoke-ProbeButton '工具'
    $null=Find-ProbeControl '坐标与颜色' ([ControlType]::Button)
    $main=$process.MainWindowHandle
    $overlay=Open-TestPicker '坐标与颜色'
    Send-PickEvent 256 27
    $null=Find-ProbeControl '框选截图' ([ControlType]::Button)
    $overlay=Open-TestPicker '坐标与颜色'
    Send-PickEvent 512 0 120 122
    Send-PickEvent 256 39
    Send-PickEvent 256 13
    $null=Find-ProbeControl '121,122'
    $null=Find-ProbeControl '#3472B4'
    $overlay=Open-TestPicker '框选截图'
    Send-PickEvent 513 1 129 129
    Send-PickEvent 512 1 100 110
    Send-PickEvent 514 0 100 110
    $null=Find-ProbeControl '100,110'
    $limit=[datetime]::UtcNow.AddSeconds(5)
    do {
        Start-Sleep -Milliseconds 100
        $png=Get-ChildItem -LiteralPath (Join-Path $root 'resources') -Filter *.png -ErrorAction SilentlyContinue
    } until ($png -or [datetime]::UtcNow -gt $limit)
    $bitmap=[System.Drawing.Bitmap]::new($png.FullName)
    try {
        if ($bitmap.Width -ne 30 -or $bitmap.Height -ne 20 -or $bitmap.GetPixel(0,0).Name -ne 'ff3472b4') { throw 'Wrong crop' }
    } finally {$bitmap.Dispose()}
    $overlay=Open-TestPicker '拾取窗口'
    Send-PickEvent 513 1 120 122
    Send-PickEvent 514 0 120 122
    $null=Find-ProbeControl '坐标与颜色' ([ControlType]::Button)
    $overlay=Open-TestPicker '坐标与颜色'
    Send-PickEvent 513 1 120 122
    Send-PickEvent 514 0 120 122
    $null=Find-ProbeControl '80,82'
    $null=Find-ProbeControl '120,122'
    $null=Find-ProbeControl '#3472B4'
    Invoke-ProbeButton '关闭'
    if (!$process.WaitForExit(5000)) {throw 'Window did not close'}
    Write-Output 'Escape, restore, nudge, color, reverse crop, bind and client coordinates passed.'
} finally {
    if (!$process.HasExited) { $process.Kill();$process.WaitForExit() }
    $process.Dispose()
    $null=[PickProbe]::SetThreadDpiAwarenessContext($oldDpi)
}
