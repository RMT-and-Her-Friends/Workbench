param([ValidateRange(60,86400)][int]$Seconds=3600)
$ErrorActionPreference='Stop'
if ($env:USERNAME -ne 'WDAGUtilityAccount') { throw 'Use a dedicated Windows Sandbox' }
$work=(New-Item -ItemType Directory -Path C:\Beta).FullName
Copy-Item -Path C:\Kit\* -Destination $work -Recurse
Set-Location $work
New-Item -ItemType Directory -Path target\release | Out-Null
tar.exe -xf candidate.zip -C target\release
if ($LASTEXITCODE) { throw 'Cannot extract candidate' }
$env:PATH="$work\target\release;$work;"+$env:PATH
$env:RMT_WORKBENCH_EXE="$work\target\release\rmt-workbench.exe"
$env:RMT_SOAK_SECONDS="$Seconds"
$results='C:\Results\status.txt'
function Invoke-Check([string]$label,[string]$exe,[string]$parameters) {
    $run=Start-Process -FilePath "$work\$exe" -ArgumentList $parameters -WorkingDirectory $work -WindowStyle Hidden -PassThru -Wait -RedirectStandardOutput "$work\$label.out" -RedirectStandardError "$work\$label.err"
    Copy-Item -LiteralPath "$work\$label.out","$work\$label.err" -Destination C:\Results
    Add-Content -LiteralPath $results -Value "$label exit=$($run.ExitCode)"
    if ($label -in 'roundtrip','drag' -and ($run.ExitCode -ne 0 -or
        !(Select-String -LiteralPath "$work\$label.out" -SimpleMatch '1 passed; 0 failed' -Quiet))) {
        throw "The isolated input check $label did not run exactly one passing test"
    }
}
if (Test-Path -LiteralPath .\rmt-input-test.exe) {
    Copy-Item -LiteralPath target\release\plugins\rmt-input\bin\rmt-input.exe -Destination .
    Invoke-Check drag rmt-input-test.exe '--ignored desktop_cancel_releases_drag --nocapture'
    Invoke-Check roundtrip rmt-macro-service-test.exe '--ignored desktop_roundtrip --nocapture'
}
Invoke-Check candidate node.exe 'conformance/candidate-windows.mjs'
Copy-Item -LiteralPath .\test-host.exe -Destination $env:RMT_WORKBENCH_EXE -Force
if (Test-Path -LiteralPath .\rmt-input-test.exe) {
    $env:RMT_SANDBOX_FOCUS='1'
    Invoke-Check functions node.exe 'conformance/record-windows.mjs --probe-f8'
    Invoke-Check record node.exe 'conformance/record-windows.mjs'
    Invoke-Check automation node.exe 'conformance/automation-windows.mjs --input-only'
    Invoke-Check triggers node.exe 'conformance/triggers-windows.mjs'
}
foreach ($test in 'ai','ai-recovery','delivery','task-center','calendar','parallel-macros','recovery','onboarding','views','upgrade','profile','endurance') {
    Invoke-Check $test node.exe "conformance/$test-windows.mjs"
}
Add-Content -LiteralPath $results -Value 'FINISHED - check every exit code and both Rust test counts'
