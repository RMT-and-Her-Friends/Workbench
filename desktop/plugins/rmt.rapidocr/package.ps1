param([string]$Destination = (Join-Path $PSScriptRoot '..\..\target\debug\plugins'))
$ErrorActionPreference = 'Stop'
$node = (Get-Command node.exe -CommandType Application | Select-Object -First 1).Source
& $node --no-warnings -e "require('node:ffi'); if(process.arch!=='x64'||process.platform!=='win32'||process.versions.node.split('.')[0]!=='26')process.exit(1)"
if ($LASTEXITCODE) { throw 'Requires Windows x64 Node.js 26 with node:ffi' }
$target = Join-Path $Destination 'rmt.rapidocr'
New-Item -ItemType Directory -Force -Path "$target\models" | Out-Null
foreach ($name in 'main.mjs','RapidOcrOnnx.dll','README.md') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $target -Force
}
Copy-Item -Path "$PSScriptRoot\models\*" -Destination "$target\models" -Force
Copy-Item -LiteralPath $node -Destination "$target\node.exe" -Force
Copy-Item -LiteralPath (Join-Path (Split-Path $node) 'LICENSE') -Destination "$target\NODE-LICENSE.txt" -Force
Copy-Item -LiteralPath "$PSScriptRoot\plugin.json" -Destination $target -Force
$archive = Join-Path $PSScriptRoot '..\..\target\rmt.rapidocr-win-x64.zip'
Compress-Archive -LiteralPath $target -DestinationPath $archive -Force
Get-Item -LiteralPath $archive | Select-Object FullName,Length
