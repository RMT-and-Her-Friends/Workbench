/** JSON values accepted by the Workbench protocol. */
export type JsonPrimitive = string | number | boolean | null
export type JsonValue = JsonPrimitive | JsonValue[] | { [key: string]: JsonValue }
export type JsonObject = { [key: string]: JsonValue }

/** Parameters sent by the host in the `initialize` request. */
export interface InitInfo {
  protocol: number
  hostApi: string
  id: string
  version: string
  grants: string[]
  reason: string
  messageLimit: number
  queue: number
  timeout: number
}

export type Handler = (ctx: Context, params: JsonObject) => unknown | Promise<unknown>

/**
 * Per-request context. It mirrors the Rust SDK `Context` and adds
 * `signal` for cooperative cancellation.
 */
export interface Context {
  readonly init: Readonly<InitInfo>
  readonly operation: string | undefined
  readonly signal: AbortSignal
  readonly cancelled: boolean
  /** Raw host protocol call. Flow tokens and operation ids are attached automatically. */
  call(method: string, params?: JsonObject): Promise<JsonValue>
  /** Private extension storage. Requires the `storage.private` grant. */
  get(key: string): Promise<JsonValue>
  set(key: string, value: JsonValue): Promise<void>
  remove(key: string): Promise<void>
  setting(id: string): Promise<JsonValue>
  platform(): Promise<JsonValue>
  /** List valid contributions to an extension point declared by this package. */
  points(point: string): Promise<JsonValue>
  service(service: string, data: JsonValue): Promise<JsonValue>
  subscribe(service: string): Promise<JsonValue>
  unsubscribe(service: string): Promise<JsonValue>
  publish(service: string, data: JsonValue): Promise<void>
  update(surface: string, data: JsonValue): Promise<void>
  /** Push data to every mounted surface of this extension; optionally filter by view id. */
  broadcast(data: JsonValue, view?: string): Promise<void>
  /** Acknowledge a long-running task before producing side effects. */
  acceptTask(taskId: string, name: string, background?: boolean): Promise<JsonValue>
  progress(taskId: string, data: JsonValue): Promise<void>
  /** Finish a task with an explicit terminal state (defaults to completed). */
  finish(taskId: string, data: JsonValue, outcome?: 'completed' | 'failed' | 'cancelled'): Promise<void>
}

export const PROTOCOL = 2
export const HOST_API = '1.0.0'
export const INITIAL_LIMIT = 256 * 1024
