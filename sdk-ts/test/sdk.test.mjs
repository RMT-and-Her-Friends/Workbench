import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import test from 'node:test'
import assert from 'node:assert/strict'

const here = path.dirname(fileURLToPath(import.meta.url))
const backend = path.join(here, 'fixtures', 'backend.mjs')

class Peer {
  constructor({ queue = 8, timeout = 2000 } = {}) {
    this.queue = queue
    this.timeout = timeout
    this.buffer = Buffer.alloc(0)
    this.pending = new Map()
    this.hostRequests = []
    this.serial = 0
    this.stderr = ''
    this.child = spawn(process.execPath, [backend], { stdio: ['pipe', 'pipe', 'pipe'] })
    this.child.stderr.on('data', chunk => { this.stderr += chunk })
    this.child.stdout.on('data', chunk => this.receive(chunk))
    this.exit = new Promise(resolve => this.child.once('exit', (code, signal) => resolve({ code, signal })))
  }

  receive(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk])
    while (this.buffer.length >= 4) {
      const length = this.buffer.readUInt32LE(0)
      if (this.buffer.length < 4 + length) return
      const message = JSON.parse(this.buffer.subarray(4, 4 + length).toString('utf8'))
      this.buffer = this.buffer.subarray(4 + length)
      if (message.method) this.hostRequest(message)
      else {
        const waiter = this.pending.get(message.id)
        if (!waiter) continue
        this.pending.delete(message.id)
        if (message.error) waiter.reject(Object.assign(new Error(message.error.message), { code: message.error.message, detail: message.error.data }))
        else waiter.resolve(message.result)
      }
    }
  }

  hostRequest(message) {
    this.hostRequests.push(message)
    if (!message.id) return
    let result = null
    switch (message.method) {
      case 'storage.get': result = 'stored-value'; break
      case 'command.execute': result = 'other-result'; break
      case 'task.accept': result = { accepted: true }; break
      case 'task.progress':
      case 'task.finish': result = null; break
    }
    this.send({ jsonrpc: '2.0', id: message.id, result })
  }

  send(message) {
    const body = Buffer.from(JSON.stringify(message), 'utf8')
    const header = Buffer.alloc(4)
    header.writeUInt32LE(body.length, 0)
    this.child.stdin.write(Buffer.concat([header, body]))
  }

  call(method, params = {}) {
    const id = `h-${++this.serial}`
    const promise = new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }))
    this.send({ jsonrpc: '2.0', id, method, params })
    return { id, promise }
  }

  notify(method, params = {}) {
    this.send({ jsonrpc: '2.0', method, params })
  }

  async initialize({ queue = this.queue, timeout = this.timeout } = {}) {
    const { promise } = this.call('initialize', {
      protocol: 2, hostApi: '1.0.0', id: 'test.extension', version: '1.0.0',
      grants: ['storage.private'], reason: 'test', messageLimit: 256 * 1024, queue, timeout,
    })
    assert.deepEqual(await promise, { id: 'test.extension', protocol: 2 })
    const activated = await this.call('activate').promise
    assert.deepEqual(activated, { hostApi: '1.0.0' })
  }

  async close() {
    this.child.stdin.end()
    const result = await Promise.race([this.exit, new Promise(resolve => setTimeout(() => resolve({ timeout: true }), 2000))])
    if (result.timeout) this.child.kill()
    return result
  }
}

test('initialize and command routing', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    const result = await peer.call('command.execute', { command: 'test.echo', args: { a: 1 }, caller: 'other.package' }).promise
    assert.deepEqual(result, { args: { a: 1 }, caller: 'other.package' })
    const unknown = await peer.call('command.execute', { command: 'test.unknown', args: {} }).promise.catch(error => error)
    assert.equal(unknown.code, 'methodNotFound')
  } finally {
    const exit = await peer.close()
    assert.equal(exit.code, 0)
  }
})

test('typed and unexpected errors stay stable', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    const denied = await peer.call('command.execute', { command: 'test.fail', args: {} }).promise.catch(error => error)
    assert.equal(denied.code, 'permissionDenied')
    assert.equal(denied.detail, 'missing-grant')
    const boom = await peer.call('command.execute', { command: 'test.boom', args: {} }).promise.catch(error => error)
    assert.equal(boom.code, 'extensionError')
    assert.match(peer.stderr, /handler error/)
    assert.match(peer.stderr, /secret stack should stay on stderr/)
  } finally {
    await peer.close()
  }
})

test('host calls receive flow token, operation id and results', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    const result = await peer.call('command.execute', {
      command: 'test.outgoing', args: {}, operationId: 'op-42', _context: 'flow-token',
    }).promise
    assert.deepEqual(result, {
      stored: 'stored-value', other: 'other-result', accepted: { accepted: true }, operation: 'op-42',
    })
    const byMethod = Object.fromEntries(peer.hostRequests.filter(message => message.id).map(message => [message.method, message.params]))
    assert.equal(byMethod['storage.get'].key, 'greeting')
    assert.equal(byMethod['command.execute']._context, 'flow-token')
    assert.equal(byMethod['command.execute'].command, 'other.cmd')
    assert.equal(byMethod['task.accept'].operationId, 'op-42')
    assert.equal(byMethod['task.progress'].operationId, 'op-42')
    assert.equal(byMethod['task.finish'].operationId, 'op-42')
  } finally {
    await peer.close()
  }
})

test('requests run concurrently and cancel through $/cancelRequest', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    const started = Date.now()
    const first = peer.call('command.execute', { command: 'test.slow', args: { ms: 180 } })
    const second = peer.call('command.execute', { command: 'test.slow', args: { ms: 180 } })
    assert.deepEqual(await Promise.all([first.promise, second.promise]), [{ waited: 180 }, { waited: 180 }])
    assert.ok(Date.now() - started < 330, 'slow handlers should overlap')

    const waiting = peer.call('command.execute', { command: 'test.wait', args: {} })
    await new Promise(resolve => setTimeout(resolve, 80))
    const cancelStart = Date.now()
    peer.send({ jsonrpc: '2.0', method: '$/cancelRequest', params: { id: waiting.id } })
    const cancelled = await waiting.promise.catch(error => error)
    assert.equal(cancelled.code, 'cancelled')
    assert.ok(Date.now() - cancelStart < 500, 'cancellation should abort the handler promptly')
  } finally {
    await peer.close()
  }
})

test('queue limit rejects excess requests without closing the pipe', async () => {
  const peer = new Peer({ queue: 1 })
  try {
    await peer.initialize({ queue: 1 })
    const slow = peer.call('command.execute', { command: 'test.slow', args: { ms: 160 } })
    const rejected = await peer.call('command.execute', { command: 'test.echo', args: {} }).promise.catch(error => error)
    assert.equal(rejected.code, 'stateBusy')
    assert.deepEqual(await slow.promise, { waited: 160 })
  } finally {
    await peer.close()
  }
})

test('ctx.broadcast forwards optional view filter to every host mount', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    assert.deepEqual(await peer.call('command.execute', { command: 'test.broadcast', args: {} }).promise, { sent: true })
    const broadcasts = peer.hostRequests.filter(message => message.id && message.method === 'surface.broadcast').map(message => message.params)
    assert.deepEqual(broadcasts, [{ data: { x: 1 } }, { data: { x: 2 }, view: 'author.view' }])
  } finally {
    await peer.close()
  }
})

test('ctx.finish sends explicit failed and cancelled terminal flags', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    assert.deepEqual(await peer.call('command.execute', { command: 'test.outcomes', args: {} }).promise, { sent: true })
    const finishes = peer.hostRequests.filter(message => message.id && message.method === 'task.finish').map(message => message.params)
    assert.deepEqual(finishes.map(item => [item.taskId, item.failed === true, item.cancelled === true]), [
      ['local-done', false, false],
      ['local-failed', true, false],
      ['local-cancelled', false, true],
    ])
  } finally {
    await peer.close()
  }
})

test('notifications are ordered, unknown notifications ignored and deactivate closes cleanly', async () => {
  const peer = new Peer()
  try {
    await peer.initialize()
    peer.notify('registry.changed', { revision: 7 })
    peer.notify('registry.changed', { revision: 8 })
    peer.notify('unknown.notification', {})
    await new Promise(resolve => setTimeout(resolve, 50))
    assert.deepEqual(await peer.call('command.execute', { command: 'test.seen', args: {} }).promise, { seen: [7, 8] })
    const stopped = await peer.call('deactivate', { reason: 'test' }).promise
    assert.equal(stopped, null)
  } finally {
    const exit = await peer.close()
    assert.equal(exit.code, 0)
  }
})

test('protocol violations fail initialization', async () => {
  const peer = new Peer()
  try {
    const { promise } = peer.call('initialize', { protocol: 999 })
    const failure = await promise.catch(error => error)
    assert.equal(failure.code, 'packageProtocol')
    const exit = await peer.close()
    assert.equal(exit.code, 0)
  } finally {
    peer.child.kill()
  }
})
