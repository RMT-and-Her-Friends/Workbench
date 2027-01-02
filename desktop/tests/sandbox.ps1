# Requires PowerShell 7 and the Windows Sandbox CLI. No host-wide input.
$ErrorActionPreference='Stop'
$desktop=Split-Path $PSScriptRoot
$root=Join-Path $desktop ('target\sandbox-'+[guid]::NewGuid())
$inputDir=Join-Path $root 'input'
$outputDir=Join-Path $root 'out'
$null=Get-Command wsb.exe
$running=wsb.exe list --raw | ConvertFrom-Json
if ($LASTEXITCODE -or !$running -or $running.WindowsSandboxEnvironments.Count) {
    throw 'Sandbox unavailable or already in use. No existing sessions were changed.'
}
$archive=python -I -B -X utf8 (Join-Path $PSScriptRoot 'transfer.py') --sandbox | Select-Object -Last 1
if ($LASTEXITCODE -or !(Test-Path -LiteralPath $archive -PathType Leaf)) { throw 'Missing test export' }
$null=New-Item -ItemType Directory -Path $inputDir,$outputDir
Copy-Item -LiteralPath $archive,(Join-Path $desktop 'target\debug\rmt-desktop.exe') -Destination $inputDir
foreach ($name in 'workspace.ps1','sandbox-guest.ps1') {
    Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot $name) | Set-Content -LiteralPath (Join-Path $inputDir $name) -Encoding utf8BOM
}
@'
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
$ErrorActionPreference='Stop'
& 'C:\Probe\workspace.ps1' -Sandbox
'@ | Set-Content -LiteralPath (Join-Path $inputDir 'start.ps1') -Encoding utf8BOM
$config=@"
<Configuration>
  <Networking>Disable</Networking>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <AudioInput>Disable</AudioInput>
  <MappedFolders>
    <MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($inputDir))</HostFolder><SandboxFolder>C:\Probe</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($outputDir))</HostFolder><SandboxFolder>C:\Results</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
</Configuration>
"@
$sandbox=wsb.exe start --config $config --raw | ConvertFrom-Json
if ($LASTEXITCODE -or !$sandbox.Id) { throw 'Could not start Windows Sandbox' }
$id=[guid]::Parse($sandbox.Id)
Write-Output "Created $id / $root"
try {
    Start-Process -FilePath wsb.exe -ArgumentList "connect --id $id" -WindowStyle Hidden
    $limit=[datetime]::UtcNow.AddSeconds(90)
    do {
        Start-Sleep -Seconds 2
        $ready=wsb.exe exec --id $id -r ExistingLogin -c 'cmd.exe /d /c if exist C:\Probe\start.ps1 echo ready>C:\Results\ready.txt' --raw 2>$null
    } until ((Test-Path "$outputDir\ready.txt") -or [datetime]::UtcNow -gt $limit)
    if (!(Test-Path "$outputDir\ready.txt")) {throw "Guest login unavailable $ready"}
    $run=wsb.exe exec --id $id -r ExistingLogin -c 'cmd.exe /d /c powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -WindowStyle Hidden -File C:\Probe\start.ps1 > C:\Results\console.txt 2>&1' --raw | ConvertFrom-Json
    $exit=$LASTEXITCODE
    Get-Content -LiteralPath "$outputDir\console.txt" -Encoding utf8
    if ($exit -or $run.ExitCode -ne 0) {throw 'Offline guest test failed'}
    python -I -B -X utf8 (Join-Path $PSScriptRoot 'sandbox-verify.py') $root
    if ($LASTEXITCODE) { throw 'Guest data mismatch' }
} finally {
    wsb.exe stop --id $id --raw
    if ($LASTEXITCODE) { throw "Check the test sandbox $id" }
}
