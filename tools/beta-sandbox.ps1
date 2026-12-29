# PowerShell 7, repository root. Prepare a kit without starting the VM.
[CmdletBinding()]
param([ValidateRange(60,86400)][int]$Seconds=3600, [switch]$InputTests)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot\..").Path
if (!$IsWindows -or (Get-Location).Path -ne $root) { throw 'Run in the repository root on Windows with PowerShell 7' }
$kit=Join-Path $root ('dist\sandbox-'+[guid]::NewGuid().ToString('N'))
$inbox=(New-Item -ItemType Directory -Path "$kit\input").FullName
$logs=(New-Item -ItemType Directory -Path "$kit\logs").FullName
function Assert-BuildSuccess {
    if ($LASTEXITCODE -ne 0) { throw "Build failed ($LASTEXITCODE)" }
}
$metadata=cargo metadata --locked --offline --no-deps --format-version 1 | ConvertFrom-Json
Assert-BuildSuccess
$release=Join-Path $metadata.target_directory 'release'
try {
    cargo build -p rmt-workbench --locked --release --features sandbox-e2e
    Assert-BuildSuccess
    Copy-Item -LiteralPath "$release\rmt-workbench.exe" -Destination "$inbox\test-host.exe"
} finally {
    npm run package:candidate
    Assert-BuildSuccess
}
$archive=@(Get-ChildItem -LiteralPath dist/beta-candidate -Filter 'rmt-workbench-*-windows-x64.zip')
if ($archive.Count -ne 1) { throw 'Expected one x64 candidate archive' }
Copy-Item -LiteralPath $archive[0].FullName -Destination "$inbox\candidate.zip"
Copy-Item -LiteralPath (Get-Command node.exe).Source -Destination "$inbox\node.exe"
Copy-Item -LiteralPath 'package.json' -Destination $inbox
foreach ($folder in 'packs/examples','conformance','tools') {
    git ls-files --cached --others --exclude-standard -- $folder | ForEach-Object {
        if ($_ -match '^[a-zA-Z0-9_./-]+\.(js|mjs|cs|json|ps1)$' -and (Test-Path -LiteralPath $_ -PathType Leaf)) {
            $out=Join-Path $inbox $_
            $null=New-Item -ItemType Directory -Force -Path (Split-Path -Parent $out)
            Copy-Item -LiteralPath $_ -Destination $out
        }
    }
}
if ($InputTests) {
    $build=cargo test --locked -p rmt-input -p rmt-workbench --bins --no-run --message-format=json
    Assert-BuildSuccess
    foreach ($line in $build) {
        $event=ConvertFrom-Json $line
        if ($event.executable -and $event.profile.test) {
            Copy-Item -LiteralPath $event.executable -Destination "$inbox\$($event.target.name)-test.exe"
        }
    }
    foreach ($bin in 'rmt-input-test.exe','rmt-workbench-test.exe') {
        if (!(Test-Path -LiteralPath "$inbox\$bin")) { throw "Missing $bin" }
    }
}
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
  <LogonCommand><Command>powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -File C:\Kit\tools\beta-guest.ps1 -Seconds $Seconds</Command></LogonCommand>
</Configuration>
"@ | Set-Content "$kit\beta.wsb" -Encoding utf8
Write-Output "Open $kit\beta.wsb in a clean Windows Sandbox. Results: $logs"
