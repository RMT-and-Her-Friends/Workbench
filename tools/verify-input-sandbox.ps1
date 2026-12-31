# PowerShell 7, repository root. Build the input-only kit. Pass -Start for a fresh VM.
[CmdletBinding()]
param([ValidateRange(60,86400)][int]$Seconds=180, [switch]$Start)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot\..").Path
if (!$IsWindows -or (Get-Location).Path -ne $root) { throw 'Run in the repository root on Windows with PowerShell 7' }
$kit=Join-Path $root ('dist\input-sandbox-'+[guid]::NewGuid().ToString('N'))
$inbox=(New-Item -ItemType Directory -Path "$kit\input").FullName
$logs=(New-Item -ItemType Directory -Path "$kit\logs").FullName
$target=if ($env:CARGO_TARGET_DIR) {$env:CARGO_TARGET_DIR} else {'target'}
Copy-Item -LiteralPath 'tools/input-guest.cmd' -Destination $inbox
foreach ($file in 'rmt-input.exe','vcruntime140.dll','vcruntime140_1.dll'){
    Copy-Item -LiteralPath "$target\debug\$file" -Destination $inbox
}
Write-Output $kit

& "$PSScriptRoot\stage-input-tests.ps1" -Destination $inbox
$build=cargo test --locked -p rmt-workbench --bin rmt-workbench --no-run --message-format=json
if ($LASTEXITCODE -ne 0) {throw "宿主快捷键测试编译失败"}
$hostTests=$build | ConvertFrom-Json | Where-Object { $_.executable -and $_.profile.test -and $_.target.name -eq 'rmt-workbench' }
if (@($hostTests).Count -ne 1) {throw "缺少唯一宿主测试程序"}
# 宿主使用 Windows 图形子系统。管道让 PowerShell 等到测试列表输出完成。
$listing=& $hostTests.executable --list --ignored | Out-String -Stream
if ($LASTEXITCODE -ne 0 -or $listing -notcontains 'services::shortcuts::subscriptions::tests::sandbox_shared_shortcuts: test') {throw "缺少共享快捷键案例"}
Copy-Item -LiteralPath $hostTests.executable -Destination (Join-Path $inbox 'rmt-workbench-test.exe')
$src=[System.Security.SecurityElement]::Escape($inbox)
$dst=[System.Security.SecurityElement]::Escape($logs)
@"
<Configuration>
  <Networking>Disable</Networking>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <MemoryInMB>6144</MemoryInMB>
  <MappedFolders>
    <MappedFolder><HostFolder>$src</HostFolder><SandboxFolder>C:\Kit</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$dst</HostFolder><SandboxFolder>C:\Results</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand><Command>cmd.exe /d /c C:\Kit\input-guest.cmd</Command></LogonCommand>
</Configuration>
"@ | Set-Content "$kit\input.wsb" -Encoding utf8
if ($Start) {
    if (Get-Process -Name WindowsSandbox,WindowsSandboxClient,WindowsSandboxRemoteSession,WindowsSandboxServer -ErrorAction SilentlyContinue) {throw 'A Sandbox is already open'}
    $vm=Start-Process -FilePath 'WindowsSandbox.exe' -ArgumentList ('"'+$kit+'\input.wsb"') -WindowStyle Hidden -PassThru
    for($i=0;$i -lt $Seconds;$i+=2){
        Start-Sleep -Seconds 2
        if(Test-Path -LiteralPath "$logs\status.txt"){
            $status=Get-Content -LiteralPath "$logs\status.txt"
            if($status -contains 'FINISHED'){Write-Output $status;return}
            if($status -match '^FAIL'){throw "$status"}
        }
        if($vm.HasExited -and $vm.ExitCode -ne 0){throw "Windows Sandbox exited with $($vm.ExitCode)"}
    }
    throw 'No Sandbox completion receipt'
}
