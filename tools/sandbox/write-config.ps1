# 仅将命令和两个映射目录交给一次性沙盒，来宾不能改写测试输入。
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$InputDirectory,
    [Parameter(Mandatory)][string]$ResultsDirectory,
    [Parameter(Mandatory)][string]$OutputFile,
    [Parameter(Mandatory)][string]$GuestCommand
)
$ErrorActionPreference='Stop'
$src=[System.Security.SecurityElement]::Escape($InputDirectory)
$dst=[System.Security.SecurityElement]::Escape($ResultsDirectory)
$command=[System.Security.SecurityElement]::Escape($GuestCommand)
@"
<Configuration>
  <Networking>Disable</Networking>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <MemoryInMB>6144</MemoryInMB>
  <MappedFolders>
    <MappedFolder><HostFolder>$src</HostFolder><SandboxFolder>C:\Kit</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$dst</HostFolder><SandboxFolder>C:\Results</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand><Command>$command</Command></LogonCommand>
</Configuration>
"@ | Set-Content -LiteralPath $OutputFile -Encoding utf8
