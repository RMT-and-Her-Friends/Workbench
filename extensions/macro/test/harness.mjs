import { spawn } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
export const root = path.resolve(here, '..', '..', '..')
export const dist = path.join(root, 'dist', 'extensions')
export const executable = path.join(root, 'dist', 'extensions', 'rmt.macro', 'bin', 'windows-x86_64', 'rmt-macro.exe')
export const basicExecutable = path.join(root, 'dist', 'extensions', 'rmt.macro.basic', 'bin', 'windows-x86_64', 'rmt-macro-basic.exe')

export async function readJson(file) {
  return JSON.parse(await readFile(file, 'utf8'))
}

export async function loadExtensionSource(id) {
  const dir = path.join(dist, id)
  const manifest = await readJson(path.join(dir, 'extension.json'))
  const zh = await readJson(path.join(dir, 'i18n', 'zh-CN.json'))
  const en = await readJson(path.join(dir, 'i18n', 'en.json'))
  return { dir, manifest, zh, en }
}

class ExtensionProcess {
  constructor(host, id, file) {
    this.host = host
    this.id = id
    this.file = file
    this.buffer = Buffer.alloc(0)
    this.pending = new Map()
    this.serial = 0
    this.stderr = ''
    this.calls = []
    this.updates = []
    this.exited = false
    this.exit = new Promise(resolve => {
      this.child = spawn(file, [], { cwd: path.dirname(file), stdio: ['pipe', 'pipe', 'pipe'] })
      this.child.once('exit', (code, signal) => {
        this.exited = true
        resolve({ code, signal })
      })
      this.child.stderr.on('data', chunk => { this.stderr += chunk })
      this.child.stdout.on('data', chunk => this.receive(chunk))
    })
  }

  receive(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk])
    while (this.buffer.length >= 4) {
      const length = this.buffer.readUInt32LE(0)
      if (this.buffer.length < 4 + length) return
      const message = JSON.parse(this.buffer.subarray(4, 4 + length).toString('utf8'))
      this.buffer = this.buffer.subarray(4 + length)
      if (message.method) {
        void this.host.handleHostRequest(this, message)
      } else {
        const waiter = this.pending.get(message.id)
        if (!waiter) continue
        this.pending.delete(message.id)
        waiter(message.error ? { ok: false, error: message.error } : { ok: true, value: message.result })
      }
    }
  }

  send(message) {
    if (this.exited) throw new Error(`${this.id} backend has exited`)
    const body = Buffer.from(JSON.stringify(message), 'utf8')
    const header = Buffer.alloc(4)
    header.writeUInt32LE(body.length, 0)
    this.child.stdin.write(Buffer.concat([header, body]))
  }

  request(method, params = {}) {
    const id = `h-${++this.serial}`
    const result = new Promise(resolve => this.pending.set(id, resolve))
    this.send({ jsonrpc: '2.0', id, method, params })
    return result
  }

  async call(method, params = {}) {
    const response = await this.request(method, params)
    if (!response.ok) {
      const error = new Error(response.error?.message ?? 'extensionError')
      error.code = response.error?.message ?? 'extensionError'
      error.detail = response.error?.data
      throw error
    }
    return response.value
  }

  notify(method, params = {}) {
    this.send({ jsonrpc: '2.0', method, params })
  }

  async start({ grants = [] } = {}) {
    const initialized = await this.request('initialize', {
      protocol: 2,
      hostApi: '1.0.0',
      id: this.id,
      version: '0.1.0',
      grants,
      reason: 'test',
      messageLimit: 256 * 1024,
      queue: 32,
      timeout: 4000,
    })
    if (!initialized.ok || initialized.value?.protocol !== 2) throw new Error('initialize failed: ' + JSON.stringify(initialized))
    await this.call('activate', {})
    return this
  }

  async close() {
    if (this.exited) return this.exit
    try {
      await this.request('deactivate', { reason: 'test' })
    } catch {
      // The host is allowed to tear the pipe down after replying.
    }
    this.child.stdin.end()
    const result = await Promise.race([
      this.exit,
      new Promise(resolve => setTimeout(() => resolve({ timeout: true }), 2000)),
    ])
    if (result.timeout) this.child.kill()
    return result
  }
}

export class TestHost {
  constructor() {
    this.storage = new Map()
    this.workers = new Map()
    this.flow = 0
    this.operation = 0
    this.points = { items: [], invalid: [], revision: 'rev-1' }
    this.routed = []
    this.broadcasts = []
    this.taskEvents = []
  }

  async startMacro(options = {}) {
    const worker = new ExtensionProcess(this, 'rmt.macro', executable)
    this.workers.set(worker.id, worker)
    this.macro = worker
    await worker.start({ grants: options.grants ?? ['storage.private'] })
    return worker
  }

  async startBasic() {
    const worker = new ExtensionProcess(this, 'rmt.macro.basic', basicExecutable)
    this.workers.set(worker.id, worker)
    this.basic = worker
    await worker.start()
    return worker
  }

  setContributions(manifest, zh, en, present = true) {
    const items = []
    if (present) {
      for (const batch of manifest.contributes ?? []) {
        for (const item of batch.items) {
          const title = {}
          if (item.titleKey) {
            title['zh-CN'] = zh[item.titleKey]
            title.en = en[item.titleKey]
          }
          items.push({ owner: 'rmt.macro.basic', item: { ...item }, title })
        }
      }
    }
    this.points = { items, invalid: [], revision: `rev-${Date.now()}-${Math.random()}` }
  }

  async invokeMacro(command, args) {
    const token = `flow-${++this.flow}`
    const operationId = `op-${++this.operation}`
    const response = await this.macro.request('command.execute', {
      command, args, caller: 'window', _context: token, operationId,
    })
    if (!response.ok) {
      const error = new Error(response.error?.message ?? 'extensionError')
      error.code = response.error?.message
      throw error
    }
    return response.value
  }

  async openSurface(surface = 'surface-1') {
    return this.macro.call('surface.open', { surface, view: 'rmt.macro.workspace', data: null })
  }

  async notifyChanged() {
    this.macro.notify('registry.changed', { revision: this.points.revision })
    await new Promise(resolve => setTimeout(resolve, 120))
  }

  async waitForRun(runId, timeout = 8000) {
    const started = Date.now()
    while (Date.now() - started < timeout) {
      const events = this.broadcasts
        .filter(item => item.from === 'rmt.macro' && item.data?.kind === 'run' && item.data.runId === runId)
        .map(item => item.data)
      const final = events.find(event => ['completed', 'failed', 'cancelled'].includes(event.state))
      if (final) return { final, events }
      await new Promise(resolve => setTimeout(resolve, 15))
    }
    throw new Error(`timed out waiting for run ${runId}; events=${JSON.stringify(this.broadcasts.map(item => item.data))}`)
  }

  async stopAll() {
    await Promise.all([...this.workers.values()].map(async worker => {
      try { await worker.close() } catch { worker.child.kill() }
    }))
  }

  async handleHostRequest(worker, message) {
    const reply = result => {
      if (message.id !== undefined) worker.send({ jsonrpc: '2.0', id: message.id, result: result ?? null })
    }
    const fail = (code, detail) => {
      if (message.id !== undefined) {
        const error = { code: -32000, message: code }
        if (detail !== undefined) error.data = detail
        worker.send({ jsonrpc: '2.0', id: message.id, error })
      }
    }
    worker.calls.push({ method: message.method, params: message.params })
    try {
      const params = message.params ?? {}
      switch (message.method) {
        case 'storage.get': {
          const bucket = this.storage.get(worker.id) ?? new Map()
          return reply(bucket.get(params.key) ?? null)
        }
        case 'storage.set': {
          if (!this.storage.has(worker.id)) this.storage.set(worker.id, new Map())
          this.storage.get(worker.id).set(params.key, JSON.parse(JSON.stringify(params.value)))
          return reply(null)
        }
        case 'storage.remove': {
          this.storage.get(worker.id)?.delete(params.key)
          return reply(null)
        }
        case 'points.list':
          return reply(this.points)
        case 'surface.update': {
          worker.updates.push({ surface: params.surface, data: params.data })
          return reply(null)
        }
        case 'surface.broadcast': {
          this.broadcasts.push({ from: worker.id, data: params.data, view: params.view })
          return reply(null)
        }
        case 'command.execute': {
          this.routed.push({ from: worker.id, params })
          if (!this.basic) return fail('extensionMissing')
          if (worker.id !== 'rmt.macro') return fail('permissionDenied')
          const forwarded = await this.basic.request('command.execute', {
            command: params.command,
            args: params.args,
            caller: worker.id,
            _context: params._context,
          })
          if (message.id !== undefined) {
            worker.send(forwarded.ok
              ? { jsonrpc: '2.0', id: message.id, result: forwarded.value }
              : { jsonrpc: '2.0', id: message.id, error: forwarded.error })
          }
          return
        }
        case 'task.accept':
        case 'task.progress':
        case 'task.finish':
          this.taskEvents.push({ from: worker.id, method: message.method, params })
          return reply({ operationId: 'test-operation' })
        default:
          return fail('permissionDenied')
      }
    } catch (error) {
      fail('extensionError', error instanceof Error ? error.message : String(error))
    }
  }
}
