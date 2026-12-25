import process from 'node:process'
import {
  HOST_API,
  INITIAL_LIMIT,
  PROTOCOL,
  type Context,
  type Handler,
  type InitInfo,
  type JsonObject,
  type JsonValue,
} from './types.js'

const FLOW_METHODS = new Set(['command.execute', 'service.call', 'service.subscribe'])

/** An error whose `code` is a stable Workbench fault key. */
export class RpcError extends Error {
  readonly code: string
  readonly detail: string | undefined

  constructor(code: string, detail?: string) {
    super(code)
    this.name = 'RpcError'
    this.code = code
    this.detail = detail
  }
}

function isObject(value: unknown): value is JsonObject {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function asObject(value: unknown): JsonObject {
  return isObject(value) ? value : {}
}

function errorReply(error: unknown): { code: string; detail?: string } {
  if (error instanceof RpcError) return error.detail === undefined ? { code: error.code } : { code: error.code, detail: error.detail }
  return { code: 'extensionError' }
}

function safeLog(...parts: unknown[]): void {
  try {
    process.stderr.write(parts.map(part => typeof part === 'string' ? part : String(part)).join(' ') + '\n')
  } catch {
    // stderr is diagnostic only.
  }
}

interface PendingCall {
  resolve(value: JsonValue): void
  reject(error: Error): void
  timer: ReturnType<typeof setTimeout>
}

/**
 * Workbench extension backend.
 *
 * Speaks length-prefixed JSON-RPC 2.0 (4-byte little-endian length) on
 * stdin/stdout, exactly like the Rust SDK. It never writes protocol data to
 * stdout outside this class; application logs belong on stderr.
 */
export class Extension {
  private readonly handlers = new Map<string, Handler>()
  private init: InitInfo | undefined
  private limit = INITIAL_LIMIT
  private initialized = false
  private closing = false
  private firstFrame = true
  private input = Buffer.alloc(0)
  private active = 0
  private serial = 0
  private readonly pending = new Map<string, PendingCall>()
  private readonly jobs = new Map<string, AbortController>()
  private notifications: Promise<void> = Promise.resolve()
  private settle: (() => void) | undefined
  private fail: ((error: Error) => void) | undefined

  /** Register a handler for an exact protocol method, or a prefixed method name. */
  on(method: string, handler: Handler): this {
    this.handlers.set(method, handler)
    return this
  }

  /** Register a command handler. The id must also be declared in extension.json. */
  command(id: string, handler: Handler): this {
    return this.on(`command.execute/${id}`, handler)
  }

  /** Register a service handler. The id must also be declared in extension.json. */
  service(id: string, handler: Handler): this {
    return this.on(`service.call/${id}`, handler)
  }

  /** Run until stdin closes or the host completes `deactivate`. */
  run(): Promise<void> {
    return new Promise<void>((resolve, reject) => {
      this.settle = resolve
      this.fail = reject
      process.stdin.on('data', (chunk: Buffer | Uint8Array) => this.receive(chunk))
      process.stdin.on('end', () => this.shutdown('end'))
      process.stdin.on('close', () => this.shutdown('close'))
      process.stdin.on('error', () => this.shutdown('error'))
      process.stdout.on('error', () => this.shutdown('stdout'))
      process.stdin.resume()
    })
  }

  private receive(chunk: Buffer | Uint8Array): void {
    try {
      this.input = this.input.length === 0
        ? Buffer.from(chunk)
        : Buffer.concat([this.input, Buffer.from(chunk)])
      while (this.input.length >= 4) {
        const length = this.input.readUInt32LE(0)
        if (length === 0 || length > this.limit) throw new Error('invalid frame length')
        if (this.input.length < 4 + length) return
        const bytes = this.input.subarray(4, 4 + length)
        this.input = this.input.subarray(4 + length)
        const message: unknown = JSON.parse(bytes.toString('utf8'))
        this.handleMessage(message)
        if (this.closing) return
      }
    } catch (error) {
      this.fatal(error)
    }
  }

  private handleMessage(raw: unknown): void {
    if (!isObject(raw) || raw.jsonrpc !== '2.0') throw new Error('invalid message')
    const hasMethod = raw.method !== undefined
    const id = raw.id
    if (hasMethod) {
      if (typeof raw.method !== 'string' || raw.result !== undefined || raw.error !== undefined) throw new Error('invalid request')
      if (id !== undefined && typeof id !== 'string') throw new Error('invalid request id')
      if (this.firstFrame) {
        this.firstFrame = false
        if (raw.method !== 'initialize' || typeof id !== 'string') throw new Error('initialize must be the first request')
        try {
          this.initialize(id, asObject(raw.params))
        } catch (error) {
          this.replyError(id, error instanceof RpcError ? error : new RpcError('packageProtocol'))
          this.beginClosing()
        }
      } else if (!this.initialized) {
        throw new Error('not initialized')
      } else if (id === undefined) {
        this.handleNotification(raw.method, asObject(raw.params))
      } else {
        this.handleRequest(id, raw.method, asObject(raw.params))
      }
      return
    }
    if (typeof id !== 'string' || (raw.result === undefined) === (raw.error === undefined)) throw new Error('invalid response')
    const pending = this.pending.get(id)
    if (!pending) return
    this.pending.delete(id)
    clearTimeout(pending.timer)
    if (raw.error !== undefined) {
      const error = asObject(raw.error)
      const code = typeof error.message === 'string' ? error.message : 'extensionError'
      const detail = typeof error.data === 'string' ? error.data : undefined
      pending.reject(new RpcError(code, detail))
    } else {
      pending.resolve(raw.result as JsonValue)
    }
  }

  private initialize(id: string, params: JsonObject): void {
    if (
      params.protocol !== PROTOCOL ||
      typeof params.hostApi !== 'string' ||
      typeof params.id !== 'string' ||
      typeof params.version !== 'string' ||
      !Array.isArray(params.grants) ||
      typeof params.reason !== 'string' ||
      !Number.isSafeInteger(params.messageLimit) || (params.messageLimit as number) < 1024 ||
      !Number.isSafeInteger(params.queue) || (params.queue as number) <= 0 ||
      !Number.isFinite(params.timeout) || (params.timeout as number) <= 0
    ) {
      throw new RpcError('packageProtocol')
    }
    const info: InitInfo = {
      protocol: params.protocol,
      hostApi: params.hostApi,
      id: params.id,
      version: params.version,
      grants: params.grants.filter((v): v is string => typeof v === 'string'),
      reason: params.reason,
      messageLimit: params.messageLimit as number,
      queue: params.queue as number,
      timeout: params.timeout as number,
    }
    this.init = info
    this.limit = info.messageLimit
    this.initialized = true
    this.send({ jsonrpc: '2.0', id, result: { id: info.id, protocol: PROTOCOL } })
  }

  private resolveHandler(method: string, params: JsonObject): Handler | undefined {
    const field = method === 'command.execute' ? 'command' : method === 'service.call' ? 'service' : 'view'
    const key = params[field]
    const exact = typeof key === 'string' ? this.handlers.get(`${method}/${key}`) : undefined
    return exact ?? this.handlers.get(method)
  }

  private handleRequest(id: string, method: string, params: JsonObject): void {
    if (this.closing) {
      this.replyError(id, new RpcError('cancelled'))
      return
    }
    const handler = this.resolveHandler(method, params)
    if (!handler) {
      if (method === 'activate' || method === 'deactivate') {
        this.reply(id, null)
        if (method === 'deactivate') this.beginClosing()
      } else {
        this.replyError(id, new RpcError('methodNotFound'))
      }
      return
    }
    if (method === 'deactivate') {
      this.runHandler(id, method, params, handler, true)
      return
    }
    if (this.active >= (this.init?.queue ?? 1)) {
      this.replyError(id, new RpcError('stateBusy'))
      return
    }
    this.runHandler(id, method, params, handler, false)
  }

  private runHandler(id: string, method: string, params: JsonObject, handler: Handler, deactivate: boolean): void {
    this.active++
    const controller = new AbortController()
    this.jobs.set(id, controller)
    const context = this.context(params, controller.signal)
    Promise.resolve()
      .then(() => handler(context, params))
      .then(value => {
        this.reply(id, value === undefined ? null : value)
      }, error => {
        if (!(error instanceof RpcError)) safeLog('handler error:', error instanceof Error ? error.stack ?? error.message : error)
        this.replyError(id, error)
      })
      .finally(() => {
        this.active--
        this.jobs.delete(id)
        if (deactivate) this.beginClosing()
      })
  }

  private handleNotification(method: string, params: JsonObject): void {
    if (method === '$/cancelRequest') {
      const id = params.id
      if (typeof id === 'string') this.jobs.get(id)?.abort(new RpcError('cancelled'))
      return
    }
    const handler = this.resolveHandler(method, params)
    if (!handler) return
    const context = this.context(params, undefined)
    this.notifications = this.notifications
      .then(() => Promise.resolve(handler(context, params)))
      .then(() => undefined, error => {
        if (!(error instanceof RpcError)) safeLog('notification handler error:', error instanceof Error ? error.stack ?? error.message : error)
      })
  }

  private context(params: JsonObject, signal: AbortSignal | undefined): Context {
    const init = this.init as InitInfo
    const flow = typeof params._context === 'string' ? params._context : undefined
    const operation = typeof params.operationId === 'string' ? params.operationId : undefined
    const jobSignal = signal ?? new AbortController().signal
    const call = async (method: string, input: JsonObject = {}): Promise<JsonValue> => {
      const outgoing: JsonObject = { ...input }
      if (flow !== undefined && FLOW_METHODS.has(method)) outgoing._context = flow
      if (operation !== undefined && method.startsWith('task.')) outgoing.operationId = operation
      return this.request(method, outgoing)
    }
    const context: Context = {
      init,
      operation,
      signal: jobSignal,
      get cancelled() {
        return jobSignal.aborted
      },
      call,
      async get(key) { return call('storage.get', { key }) },
      async set(key, value) { await call('storage.set', { key, value }) },
      async remove(key) { await call('storage.remove', { key }) },
      async setting(id) { return call('settings.get', { id }) },
      async platform() { return call('platform.info') },
      async points(point) { return call('points.list', { point }) },
      async service(service, data) { return call('service.call', { service, data }) },
      async subscribe(service) { return call('service.subscribe', { service }) },
      async unsubscribe(service) { return call('service.unsubscribe', { service }) },
      async publish(service, data) { await call('service.publish', { service, data }) },
      async update(surface, data) { await call('surface.update', { surface, data }) },
      async broadcast(data, view) {
        await call('surface.broadcast', view === undefined ? { data } : { data, view })
      },
      async acceptTask(taskId, name, background = false) {
        return call('task.accept', { taskId, name, background })
      },
      async progress(taskId, data) { await call('task.progress', { taskId, data }) },
      async finish(taskId, data, outcome = 'completed') {
        const params: JsonObject = { taskId, data }
        if (outcome === 'failed') params.failed = true
        else if (outcome === 'cancelled') params.cancelled = true
        await call('task.finish', params)
      },
    }
    return context
  }

  private request(method: string, params: JsonObject): Promise<JsonValue> {
    if (this.closing) return Promise.reject(new RpcError('disconnected'))
    return new Promise<JsonValue>((resolve, reject) => {
      const id = `sdk-${++this.serial}`
      const timer = setTimeout(() => {
        if (this.pending.delete(id)) reject(new RpcError('hostTimeout'))
      }, this.init?.timeout ?? 5000)
      this.pending.set(id, { resolve, reject, timer })
      try {
        this.send({ jsonrpc: '2.0', id, method, params })
      } catch (error) {
        clearTimeout(timer)
        this.pending.delete(id)
        reject(error instanceof Error ? error : new RpcError('extensionError'))
      }
    })
  }

  private write(payload: JsonObject): void {
    const json = JSON.stringify(payload)
    if (json === undefined) throw new RpcError('invalid')
    const body = Buffer.from(json, 'utf8')
    if (body.length > this.limit) throw new RpcError('stateTooLarge')
    const header = Buffer.allocUnsafe(4)
    header.writeUInt32LE(body.length, 0)
    process.stdout.write(Buffer.concat([header, body]))
  }

  private send(payload: JsonObject): void {
    this.write(payload)
  }

  private reply(id: string, value: unknown): void {
    try {
      this.write({ jsonrpc: '2.0', id, result: value === undefined ? null : value as JsonValue })
    } catch (error) {
      const failure = errorReply(error)
      try {
        this.writeFailure(id, failure.code, failure.detail)
      } catch (nested) {
        this.fatal(nested)
      }
    }
  }

  private replyError(id: string, error: unknown): void {
    const failure = errorReply(error)
    try {
      this.writeFailure(id, failure.code, failure.detail)
    } catch (nested) {
      this.fatal(nested)
    }
  }

  private writeFailure(id: string, code: string, detail?: string): void {
    const payload: JsonObject = { code: -32000, message: code }
    if (detail !== undefined) payload.data = detail
    this.write({ jsonrpc: '2.0', id, error: payload })
  }

  private beginClosing(): void {
    if (this.closing) return
    this.closing = true
    for (const controller of this.jobs.values()) controller.abort(new RpcError('cancelled'))
    for (const [id, pending] of this.pending) {
      clearTimeout(pending.timer)
      pending.reject(new RpcError('disconnected'))
      this.pending.delete(id)
    }
  }

  private shutdown(reason: string): void {
    this.beginClosing()
    if (!this.initialized && reason === 'error') {
      this.fail?.(new Error('stdin closed before initialize'))
    }
    const settle = this.settle
    this.settle = undefined
    this.fail = undefined
    settle?.()
  }

  private fatal(error: unknown): void {
    safeLog('[workbench-sdk]', error instanceof Error ? error.message : String(error))
    this.beginClosing()
    const fail = this.fail
    this.settle = undefined
    this.fail = undefined
    fail?.(error instanceof Error ? error : new Error(String(error)))
  }
}
