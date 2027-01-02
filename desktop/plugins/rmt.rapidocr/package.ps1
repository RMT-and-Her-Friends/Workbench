param([string]$Destination = (Join-Path $PSScriptRoot '..\..\target\debug\plugins'))
$ErrorActionPreference = 'Stop'
$build = Join-Path $PSScriptRoot '..\..\target\rapidocr'
cargo build --release --locked --manifest-path "$PSScriptRoot\Cargo.toml" --target-dir $build --target x86_64-pc-windows-msvc
if ($LASTEXITCODE) { throw 'Native OCR build failed' }
$target = Join-Path $Destination 'rmt.rapidocr'
New-Item -ItemType Directory -Force -Path "$target\models" | Out-Null
foreach ($name in 'RapidOcrOnnx.dll','README.md') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $target -Force
}
Copy-Item -Path "$PSScriptRoot\models\*" -Destination "$target\models" -Force
Copy-Item -LiteralPath "$build\x86_64-pc-windows-msvc\release\rmt-rapidocr.exe" -Destination $target -Force
Copy-Item -LiteralPath "$PSScriptRoot\plugin.json" -Destination $target -Force
foreach ($old in 'main.mjs','node.exe','NODE-LICENSE.txt') {
    $file = Join-Path $target $old
    if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file }
}
$archive = Join-Path $PSScriptRoot '..\..\target\rmt.rapidocr-win-x64.zip'
Compress-Archive -LiteralPath $target -DestinationPath $archive -Force
Get-Item -LiteralPath $archive | Select-Object FullName,Length
