# Both sandbox kits use the input provider's binary tests and the recorder's
# library tests. Building only the macro executable would run zero cases.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference='Stop'
$tests=@{
    'rmt-input' = 'input::native::desktop::desktop_cancel_releases_drag'
    'rmt_macro_service' = 'macros::recorder::desktop_sandbox::desktop_roundtrip'
}
$build=cargo test --locked -p rmt-input -p rmt-macro-service --no-run --message-format=json
if ($LASTEXITCODE -ne 0) { throw "Input test build failed ($LASTEXITCODE)" }
foreach ($line in $build) {
    $event=ConvertFrom-Json $line
    $name=$event.target.name
    if (!$event.executable -or !$event.profile.test -or !$tests.ContainsKey($name)) { continue }
    $listing=& $event.executable --list --ignored
    if ($LASTEXITCODE -ne 0 -or $listing -notcontains ($tests[$name]+': test')) {
        throw "Missing isolated input test in $name"
    }
    if ($name -eq 'rmt-input' -and $listing -notcontains 'input::native::desktop::desktop_shared_key_releases_last_holder: test') {
        throw '缺少并发持有和取消释放验证'
    }
    $file=$name.Replace('_','-')+'-test.exe'
    Copy-Item -LiteralPath $event.executable -Destination (Join-Path $Destination $file)
    $tests.Remove($name)
}
if ($tests.Count) { throw "Missing input test binaries for $($tests.Keys -join ', ')" }
