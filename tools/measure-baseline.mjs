// Measures an empty Workbench release/window baseline on Windows.
// The number includes CDP observation overhead and is not a marketing claim.
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, rm } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
if (process.platform !== 'win32') {
  console.log('SKIP: baseline measurement currently targets Windows only.')
  process.exit(0)
}
const exe = process.env.RMT_WORKBENCH_EXE || path.join(root, 'target', 'release', 'rmt-workbench.exe')
if (!existsSync(exe)) throw new Error(`Missing ${exe}. Run cargo build --release --locked first.`)
const samples = Number(process.env.BASELINE_SAMPLES || 3)
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

function memoryTree(pid) {
  const script = [
    `$root=${pid}`,
    '$all=Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,WorkingSetSize,PrivatePageCount',
    '$ids=@($root); $changed=$true',
    'while($changed){$changed=$false; foreach($p in $all){ if($ids -contains $p.ParentProcessId -and $ids -notcontains $p.ProcessId){$ids+=$p.ProcessId; $changed=$true}}}',
    '$rows=$all | Where-Object { $ids -contains $_.ProcessId }',
    '$rows | ForEach-Object { [pscustomobject]@{ pid=$_.ProcessId; parent=$_.ParentProcessId; name=$_.Name; workingSet=[int64]$_.WorkingSetSize; privateBytes=[int64]$_.PrivatePageCount } } | ConvertTo-Json -Compress',
  ].join('; ')
  const result = spawnSync('powershell.exe', ['-NoProfile', '-Command', script], { encoding: 'utf8' })
  if (result.status !== 0) throw new Error(result.stderr || 'process query failed')
  const raw = JSON.parse(result.stdout.trim() || '[]')
  return Array.isArray(raw) ? raw : [raw]
}

async function one(port) {
  const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-baseline-'))
  const started = process.hrtime.bigint()
  const child = spawn(exe, [], {
    cwd: root,
    env: {
      ...process.env,
      RMT_WORKBENCH_HOME: home,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
    },
    stdio: 'ignore',
  })
  const exit = new Promise(resolve => child.once('exit', resolve))
  let ws
  let readyMs
  try {
    let target
    for (let i = 0; i < 600; i++) {
      await sleep(25)
      try {
        const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json()
        target = targets.find(item => item.type === 'page' && item.url.includes('rmt.localhost'))
        if (target) break
      } catch {}
    }
    if (!target) throw new Error('timed out waiting for page target')
    ws = new WebSocket(target.webSocketDebuggerUrl)
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject })
    let serial = 0
    const pending = new Map()
    ws.onmessage = event => {
      const message = JSON.parse(event.data)
      const waiter = pending.get(message.id)
      if (waiter) { pending.delete(message.id); waiter(message) }
    }
    const evaluate = expression => new Promise(resolve => {
      const id = ++serial
      pending.set(id, message => resolve(message.result?.result?.value))
      ws.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression, returnByValue: true } }))
    })
    let ready = false
    for (let i = 0; i < 800; i++) {
      if (await evaluate(`document.documentElement.dataset.ready === 'true'`)) { ready = true; break }
      await sleep(25)
    }
    if (!ready) throw new Error('timed out waiting for workbench ready')
    readyMs = Number(process.hrtime.bigint() - started) / 1e6
    await sleep(3000)
    const rows = memoryTree(child.pid)
    const totalWorkingSet = rows.reduce((sum, row) => sum + row.workingSet, 0)
    const totalPrivate = rows.reduce((sum, row) => sum + row.privateBytes, 0)
    try { await evaluate('window.rmtClose?.(); true') } catch {}
    await Promise.race([exit, sleep(4000)])
    return {
      startupMs: Math.round(readyMs),
      workingSetMiB: +(totalWorkingSet / 1048576).toFixed(1),
      privateMiB: +(totalPrivate / 1048576).toFixed(1),
      processes: rows.length,
    }
  } finally {
    try { ws?.close() } catch {}
    if (child.exitCode === null) {
      spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' })
      await Promise.race([exit, sleep(3000)])
    }
    await rm(home, { recursive: true, force: true }).catch(() => {})
  }
}

const results = []
for (let i = 0; i < samples; i++) results.push(await one(9360 + i))
const median = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)]
const output = {
  date: new Date().toISOString(),
  executable: path.relative(root, exe),
  executableBytes: (await import('node:fs/promises')).stat(exe).then(s => s.size),
  platform: process.platform,
  os: os.release(),
  cpu: os.cpus()[0]?.model ?? 'unknown',
  totalMemoryGiB: +(os.totalmem() / 1024 ** 3).toFixed(1),
  node: process.version,
  note: 'Empty release workbench with CDP remote debugging enabled; includes WebView2 child processes after 3s settle.',
  samples: results,
  median: {
    startupMs: median(results.map(x => x.startupMs)),
    workingSetMiB: median(results.map(x => x.workingSetMiB)),
    privateMiB: median(results.map(x => x.privateMiB)),
  },
}
output.executableBytes = await output.executableBytes
console.log(JSON.stringify(output, null, 2))
