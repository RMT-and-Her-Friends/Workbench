// All real-window tests share the production per-user gate. A different
// RMT_WORKBENCH_HOME is a data override and cannot isolate a running user.
import { spawnSync } from 'node:child_process'
import path from 'node:path'

export function checkDesktopAvailable() {
  const script=String.raw`
    $ErrorActionPreference='Stop'
    [Console]::OutputEncoding=[Text.Encoding]::UTF8
    $dir=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'RMT\Workbench\instance'
    $lock=Join-Path $dir 'owner.lock'
    if (Test-Path -LiteralPath $lock) {
      try { [IO.File]::Open($lock,'Open','Read','None').Dispose() }
      catch { exit 2 }
    }
    [Console]::WriteLine($dir)
  `
  const result=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',script],
    {windowsHide:true,encoding:'utf8',timeout:8000})
  if (result.status===2) throw new Error('Workbench is already running. Close it before running real-window tests.')
  if (result.status!==0 || !path.isAbsolute(result.stdout.trim())) throw result.error ?? new Error('Windows user directory unavailable')
  return path.join(result.stdout.trim(),'window.endpoint')
}
