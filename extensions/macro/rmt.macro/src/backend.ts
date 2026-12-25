import process from 'node:process'
import { Extension, RpcError, type Context, type JsonObject, type JsonValue } from '@rmt/workbench-sdk'

const POINT = 'rmt.macro.actions'
const PAGE_VIEW = 'rmt.macro.workspace'
const STORAGE_KEY = 'state'
const STORAGE_VERSION = 2
const LEGACY_STORAGE_VERSION = 1
const SNAPSHOT_VERSION = 1
const MAX_MACROS = 64
const MAX_STEPS = 32
const MAX_NAME = 80
const MAX_DESCRIPTION = 500
const MAX_ACTION_ID = 128
const MAX_STATE_BYTES = 200 * 1024
const MAX_OUTPUT_CHARS = 200_000
const MAX_INPUT_CHARS = 200_000
const CANCEL_WAIT_MS = 2500
const DICTIONARY = ['zh-CN', 'en'] as const

type TitleMap = Record<string, string>
type RunOutcome = 'completed' | 'failed' | 'cancelled'

interface MacroStep {
  actionId: string
  config?: JsonObject
}

interface MacroContent {
  name: string
  description: string
  steps: MacroStep[]
}

interface StoredMacro extends MacroContent {
  id: string
  revision: number
}

interface StoredState {
  version: 2
  macros: StoredMacro[]
}

interface CatalogAction {
  id: string
  command: string
  title: TitleMap
  order: number
}

interface Catalog {
  actions: CatalogAction[]
  invalid: string[]
  revision: string
}

interface MacroInput extends MacroContent {
  id?: string
}

interface SaveRequest {
  input: MacroInput
  expectedRevision?: number
}

interface RunEvent {
  runId: string
  state: 'running' | 'cancelling' | 'completed' | 'failed' | 'cancelled'
  stepIndex?: number
  total?: number
  actionId?: string | null
  output?: string
  ok?: boolean
  code?: string
  detail?: string
  step?: number
  steps?: number
  completed?: number
}

interface ActiveRun {
  id: string
  ctx: Context
  cancelRequested: boolean
  done: Promise<void>
  emit(event: Omit<RunEvent, 'runId'>): Promise<void>
  finish(event: Omit<RunEvent, 'runId'>, outcome: RunOutcome, result: JsonValue): Promise<void>
}

let store: StoredState | undefined
let loading: Promise<StoredState> | undefined
let mutation: Promise<unknown> = Promise.resolve()
const runs = new Map<string, ActiveRun>()

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function json(value: unknown): JsonValue {
  return JSON.parse(JSON.stringify(value)) as JsonValue
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

function log(...parts: unknown[]): void {
  try {
    process.stderr.write('[rmt.macro] ' + parts.map(part => typeof part === 'string' ? part : String(part)).join(' ') + '\n')
  } catch {
    // Diagnostic only.
  }
}

function canPersist(ctx: Context): boolean {
  return ctx.init.grants.includes('storage.private')
}

function emptyState(): StoredState {
  return { version: STORAGE_VERSION, macros: [] }
}

function isRevision(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 1
}

function parseSteps(value: unknown): MacroStep[] | null {
  if (!Array.isArray(value) || value.length > MAX_STEPS) return null
  const steps: MacroStep[] = []
  for (const raw of value) {
    if (!isRecord(raw)) return null
    const actionId = typeof raw.actionId === 'string' ? raw.actionId.trim() : ''
    if (!actionId || actionId.length > MAX_ACTION_ID) return null
    const step: MacroStep = { actionId }
    if (raw.config !== undefined) {
      if (!isRecord(raw.config)) return null
      step.config = clone(raw.config) as JsonObject
    }
    steps.push(step)
  }
  return steps
}

function validateMacro(value: unknown): MacroInput {
  if (!isRecord(value)) throw new RpcError('invalid')
  const rawId = value.id
  let id: string | undefined
  if (rawId !== undefined && rawId !== null) {
    if (typeof rawId !== 'string' || !rawId || rawId.length > 80) throw new RpcError('invalid')
    id = rawId
  }
  const name = typeof value.name === 'string' ? value.name.trim() : ''
  if (!name || name.length > MAX_NAME) throw new RpcError('invalid')
  const description = value.description === undefined || value.description === null ? '' : value.description
  if (typeof description !== 'string' || description.length > MAX_DESCRIPTION) throw new RpcError('invalid')
  const steps = parseSteps(value.steps)
  if (!steps) throw new RpcError('invalid')
  const result: MacroInput = { name, description: description.trim(), steps }
  if (id !== undefined) result.id = id
  return result
}

function storedMacro(value: unknown, fallbackRevision: number): StoredMacro | null {
  try {
    if (!isRecord(value)) return null
    if (typeof value.id !== 'string' || !value.id || value.id.length > 80) return null
    const input = validateMacro(value)
    const revision = isRevision(value.revision) ? value.revision : fallbackRevision
    return { id: value.id, revision, name: input.name, description: input.description, steps: input.steps }
  } catch {
    return null
  }
}

function decodeState(raw: unknown): StoredState {
  if (raw === null || raw === undefined) return emptyState()
  if (!isRecord(raw) || !Array.isArray(raw.macros)) {
    log('stored state has an unsupported shape; starting with an empty view')
    return emptyState()
  }
  const legacy = raw.version === LEGACY_STORAGE_VERSION
  if (!legacy && raw.version !== STORAGE_VERSION) {
    log('stored state has an unsupported version; starting with an empty view')
    return emptyState()
  }
  const macros: StoredMacro[] = []
  const ids = new Set<string>()
  for (const item of raw.macros) {
    const macro = storedMacro(item, 1)
    if (macro && !ids.has(macro.id) && macros.length < MAX_MACROS) {
      ids.add(macro.id)
      macros.push(macro)
    }
  }
  if (legacy) log('migrating stored macro data from schema 1 to 2')
  return { version: STORAGE_VERSION, macros }
}

async function getStore(ctx: Context): Promise<StoredState> {
  if (store) return store
  if (loading) return loading
  if (!canPersist(ctx)) {
    store = emptyState()
    return store
  }
  loading = (async () => {
    const raw = await ctx.get(STORAGE_KEY)
    const decoded = decodeState(raw)
    store = decoded
    return decoded
  })()
  try {
    return await loading
  } finally {
    loading = undefined
  }
}

function serial<T>(task: () => Promise<T>): Promise<T> {
  const result = mutation.then(task, task) as Promise<T>
  mutation = result.then(() => undefined, () => undefined)
  return result
}

function randomId(prefix: string): string {
  const bytes = new Uint8Array(8)
  if (globalThis.crypto?.getRandomValues) globalThis.crypto.getRandomValues(bytes)
  else for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256)
  return prefix + Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
}

function newMacroId(state: StoredState): string {
  for (;;) {
    const id = randomId('macro-')
    if (!state.macros.some(macro => macro.id === id)) return id
  }
}

function newRunId(): string {
  for (;;) {
    const id = randomId('run-')
    if (!runs.has(id)) return id
  }
}

function assertStateSize(state: StoredState): void {
  const bytes = new TextEncoder().encode(JSON.stringify(state)).length
  if (bytes > MAX_STATE_BYTES) throw new RpcError('stateTooLarge')
}

async function commit(ctx: Context, next: StoredState): Promise<void> {
  assertStateSize(next)
  await ctx.set(STORAGE_KEY, json(next))
  store = next
}

async function readCatalog(ctx: Context): Promise<Catalog> {
  const raw = await ctx.points(POINT)
  if (!isRecord(raw)) return { actions: [], invalid: [], revision: '' }
  const actions: CatalogAction[] = []
  const seen = new Set<string>()
  for (const entry of Array.isArray(raw.items) ? raw.items : []) {
    if (!isRecord(entry) || !isRecord(entry.item)) continue
    const item = entry.item
    if (typeof item.id !== 'string' || typeof item.command !== 'string' || !item.id || !item.command) continue
    if (seen.has(item.id)) continue
    seen.add(item.id)
    const title: TitleMap = {}
    if (isRecord(entry.title)) {
      for (const [lang, text] of Object.entries(entry.title)) if (typeof text === 'string') title[lang] = text
    }
    actions.push({
      id: item.id,
      command: item.command,
      title,
      order: typeof item.order === 'number' ? item.order : 0,
    })
  }
  actions.sort((a, b) => a.order - b.order || a.id.localeCompare(b.id))
  const invalid = Array.isArray(raw.invalid) ? raw.invalid.filter((item): item is string => typeof item === 'string') : []
  return { actions, invalid, revision: typeof raw.revision === 'string' ? raw.revision : '' }
}

function publicActions(catalog: Catalog): JsonValue {
  return json(catalog.actions.map(action => {
    const title: TitleMap = {}
    for (const lang of DICTIONARY) if (action.title[lang]) title[lang] = action.title[lang]
    if (!Object.keys(title).length) title.en = action.id
    return { id: action.id, title }
  }))
}

function model(state: StoredState, catalog: Catalog, persistent: boolean): JsonValue {
  return json({
    version: STORAGE_VERSION,
    macros: state.macros,
    actions: publicActions(catalog),
    invalid: catalog.invalid,
    canPersist: persistent,
  })
}

async function surfaceModel(ctx: Context): Promise<JsonValue> {
  const [state, catalog] = await Promise.all([getStore(ctx), readCatalog(ctx)])
  return model(state, catalog, canPersist(ctx))
}

async function broadcast(ctx: Context, data: JsonValue): Promise<void> {
  try {
    await ctx.broadcast(data, PAGE_VIEW)
  } catch (error) {
    // A closed surface or a deactivating worker must not turn an already
    // committed save into a reported failure.
    log('broadcast failed:', error instanceof Error ? error.message : String(error))
  }
}

async function broadcastState(
  ctx: Context,
  state: StoredState,
  origin: string | null,
  change?: Record<string, unknown>,
): Promise<void> {
  await broadcast(ctx, json({
    kind: 'state',
    version: STORAGE_VERSION,
    macros: state.macros,
    origin,
    ...(change ? { change } : {}),
  }))
}

function argsOf(params: JsonObject): JsonValue | undefined {
  return params.args
}

function parseSaveRequest(args: JsonValue | undefined): SaveRequest {
  if (!isRecord(args) || !('macro' in args)) throw new RpcError('invalid')
  const input = validateMacro(args.macro)
  if (input.id !== undefined) {
    if (!isRevision(args.expectedRevision)) throw new RpcError('invalid')
    return { input, expectedRevision: args.expectedRevision }
  }
  return { input }
}

function parseSnapshotRequest(data: JsonValue | undefined): SaveRequest {
  if (!isRecord(data) || data.v !== SNAPSHOT_VERSION || !isRecord(data.draft)) throw new RpcError('invalid')
  const draft = data.draft
  const input = validateMacro(draft)
  if (input.id !== undefined) {
    if (!isRevision(draft.revision)) throw new RpcError('invalid')
    return { input, expectedRevision: draft.revision }
  }
  return { input }
}

async function saveInternal(ctx: Context, request: SaveRequest, origin: string | null): Promise<JsonValue> {
  const input = request.input
  if (!canPersist(ctx)) throw new RpcError('permissionDenied')
  return serial(async () => {
    const current = await getStore(ctx)
    let saved: StoredMacro
    let next: StoredState
    if (input.id !== undefined) {
      const index = current.macros.findIndex(macro => macro.id === input.id)
      if (index < 0) {
        await broadcastState(ctx, current, null)
        throw new RpcError('notFound')
      }
      const existing = current.macros[index] as StoredMacro
      if (existing.revision !== request.expectedRevision) {
        // Let every open editor see the newer revision so it can offer an
        // explicit reload/overwrite decision instead of silently retrying.
        await broadcastState(ctx, current, null, { kind: 'conflict', id: existing.id })
        throw new RpcError('revisionConflict')
      }
      saved = {
        id: existing.id,
        revision: existing.revision + 1,
        name: input.name,
        description: input.description,
        steps: input.steps,
      }
      const macros = current.macros.slice()
      macros[index] = saved
      next = { version: STORAGE_VERSION, macros }
    } else {
      if (current.macros.length >= MAX_MACROS) throw new RpcError('stateTooLarge')
      saved = {
        id: newMacroId(current),
        revision: 1,
        name: input.name,
        description: input.description,
        steps: input.steps,
      }
      next = { version: STORAGE_VERSION, macros: [...current.macros, saved] }
    }
    await commit(ctx, next)
    await broadcastState(ctx, next, origin, { kind: 'saved', id: saved.id, revision: saved.revision })
    return json({ macro: saved, macros: next.macros, canPersist: true })
  })
}

async function save(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  return saveInternal(ctx, parseSaveRequest(args), ctx.operation ?? null)
}

async function remove(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  if (!isRecord(args) || typeof args.id !== 'string' || !args.id || !isRevision(args.expectedRevision)) {
    throw new RpcError('invalid')
  }
  if (!canPersist(ctx)) throw new RpcError('permissionDenied')
  const id = args.id
  const expectedRevision = args.expectedRevision
  return serial(async () => {
    const current = await getStore(ctx)
    const existing = current.macros.find(macro => macro.id === id)
    if (!existing) {
      await broadcastState(ctx, current, null)
      throw new RpcError('notFound')
    }
    if (existing.revision !== expectedRevision) {
      await broadcastState(ctx, current, null, { kind: 'conflict', id })
      throw new RpcError('revisionConflict')
    }
    const next: StoredState = { version: STORAGE_VERSION, macros: current.macros.filter(macro => macro.id !== id) }
    await commit(ctx, next)
    await broadcastState(ctx, next, ctx.operation ?? null, { kind: 'deleted', id, revision: existing.revision })
    return json({ macros: next.macros, deletedId: id })
  })
}

function validateRunInput(args: unknown): string {
  if (!isRecord(args)) throw new RpcError('invalid')
  if (typeof args.input !== 'string' || args.input.length > MAX_INPUT_CHARS) throw new RpcError('invalid')
  return args.input
}

function runName(args: JsonObject, macroName?: string): string {
  const raw = args.name
  if (typeof raw === 'string' && raw.trim() && raw.length <= 256) return raw.trim()
  if (macroName) return macroName
  return 'rmt.macro.run'
}

function errorCode(error: unknown): string {
  return error instanceof RpcError ? error.code : 'extensionError'
}

async function startRun(ctx: Context, params: JsonObject): Promise<JsonValue> {
  const args = params.args
  const input = validateRunInput(args)
  if (!isRecord(args)) throw new RpcError('invalid')
  let steps: MacroStep[]
  let macroName: string | undefined
  if (Array.isArray(args.steps)) {
    const parsed = parseSteps(args.steps)
    if (!parsed) throw new RpcError('invalid')
    steps = parsed
  } else if (typeof args.macroId === 'string') {
    const state = await getStore(ctx)
    const macro = state.macros.find(item => item.id === args.macroId)
    if (!macro) throw new RpcError('notFound')
    steps = macro.steps
    macroName = macro.name
  } else {
    throw new RpcError('invalid')
  }
  if (!steps.length || steps.some(step => !step.actionId)) throw new RpcError('invalid')

  const runId = newRunId()
  const name = runName(args, macroName)
  // Reserve and bind the task BEFORE returning the handle. If the host rejects
  // the task (capacity/auth/disconnect), no action is executed.
  await ctx.acceptTask(runId, name)

  let settle!: () => void
  const done = new Promise<void>(resolve => { settle = resolve })
  const active: ActiveRun = {
    id: runId,
    ctx,
    cancelRequested: false,
    done,
    emit: event => broadcast(ctx, json({ kind: 'run', runId, ...event })),
    finish: async (event, outcome, result) => {
      await broadcast(ctx, json({ kind: 'run', runId, ...event }))
      try {
        await ctx.finish(runId, result, outcome)
      } catch (error) {
        log('failed to finish task', runId, errorCode(error))
      }
    },
  }
  runs.set(runId, active)
  void executeRun(active, steps, input).catch(async error => {
    log('run crashed', error instanceof Error ? error.stack ?? error.message : String(error))
    const result = json({ ok: false, code: errorCode(error), steps: 0 })
    await active.finish({ state: 'failed', ...result as JsonObject }, 'failed', result).catch(() => {})
  }).finally(() => {
    runs.delete(runId)
    settle()
  })
  return json({ taskId: runId, runId, state: 'running', total: steps.length })
}

async function executeRun(run: ActiveRun, steps: MacroStep[], input: string): Promise<void> {
  const { ctx, id: runId } = run
  const total = steps.length
  try {
    await ctx.progress(runId, { progress: `0/${total}`, actionId: steps[0]?.actionId ?? null }).catch(() => {})
    await run.emit({ state: 'running', stepIndex: 0, total, actionId: steps[0]?.actionId ?? null, completed: 0 })
    let current = input
    for (let index = 0; index < total; index++) {
      if (run.cancelRequested) return await finishCancelled(run, index, total)
      const step = steps[index] as MacroStep
      const catalog = await readCatalog(ctx)
      const action = catalog.actions.find(candidate => candidate.id === step.actionId)
      if (!action) {
        const result = json({ ok: false, code: 'actionUnavailable', actionId: step.actionId, step: index, steps: index })
        await run.finish({ state: 'failed', stepIndex: index, total, actionId: step.actionId, ...result as JsonObject }, 'failed', result)
        return
      }
      await ctx.progress(runId, { progress: `${index}/${total}`, actionId: step.actionId }).catch(() => {})
      let actionResult: JsonValue
      try {
        actionResult = await ctx.call('command.execute', {
          command: action.command,
          args: { input: current, config: json(step.config ?? {}) },
        })
      } catch (error) {
        if (run.cancelRequested) return await finishCancelled(run, index, total)
        const result = json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail: errorCode(error), steps: index })
        await run.finish({ state: 'failed', stepIndex: index, total, actionId: step.actionId, ...result as JsonObject }, 'failed', result)
        return
      }
      if (run.cancelRequested) return await finishCancelled(run, index + 1, total)
      if (!isRecord(actionResult) || typeof actionResult.output !== 'string') {
        const result = json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail: 'invalidOutput', steps: index })
        await run.finish({ state: 'failed', stepIndex: index, total, actionId: step.actionId, ...result as JsonObject }, 'failed', result)
        return
      }
      current = actionResult.output
      if (current.length > MAX_OUTPUT_CHARS) {
        const result = json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail: 'outputTooLarge', steps: index })
        await run.finish({ state: 'failed', stepIndex: index, total, actionId: step.actionId, ...result as JsonObject }, 'failed', result)
        return
      }
      await ctx.progress(runId, { progress: `${index + 1}/${total}`, actionId: step.actionId }).catch(() => {})
      await run.emit({
        state: 'running',
        stepIndex: index + 1,
        total,
        completed: index + 1,
        actionId: steps[index + 1]?.actionId ?? null,
      })
    }
    if (run.cancelRequested) return await finishCancelled(run, total, total)
    const result = json({ ok: true, output: current, steps: total })
    await run.finish({ state: 'completed', stepIndex: total, total, completed: total, ...result as JsonObject }, 'completed', result)
  } catch (error) {
    log('run failed unexpectedly', error instanceof Error ? error.message : String(error))
    const result = json({ ok: false, code: errorCode(error), steps: 0 })
    await run.finish({ state: 'failed', ...result as JsonObject }, 'failed', result)
  }
}

async function finishCancelled(run: ActiveRun, completed: number, total: number): Promise<void> {
  const result = json({ ok: false, code: 'cancelled', completed, steps: total })
  await run.finish({ state: 'cancelled', completed, total, ...result as JsonObject }, 'cancelled', result)
}

async function cancelRun(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  if (!isRecord(args) || typeof args.runId !== 'string' || !args.runId) throw new RpcError('invalid')
  const active = runs.get(args.runId)
  if (!active) return json({ cancelled: false })
  if (!active.cancelRequested) {
    active.cancelRequested = true
    await active.emit({ state: 'cancelling' })
  }
  return json({ cancelled: true })
}

function waitForRun(run: ActiveRun, ms: number): Promise<boolean> {
  return Promise.race([
    run.done.then(() => true),
    new Promise<boolean>(resolve => setTimeout(() => resolve(false), ms)),
  ])
}

const extension = new Extension()
  .on('surface.open', async ctx => surfaceModel(ctx))
  .on('surface.save', async (ctx, params) => {
    const request = parseSnapshotRequest(params.data)
    return saveInternal(ctx, request, null)
  })
  .on('task.cancel', async (_ctx, params) => {
    const id = typeof params.taskId === 'string' ? params.taskId : ''
    const active = runs.get(id)
    if (!active) return { cancelled: false }
    if (!active.cancelRequested) {
      active.cancelRequested = true
      await active.emit({ state: 'cancelling' })
    }
    // Host cancellation is confirmed only when the run loop has stopped and
    // reported its own terminal state. Slow actions may outlive this wait;
    // their cooperative cancellation still ends with task.finish cancelled.
    return { cancelled: await waitForRun(active, CANCEL_WAIT_MS) }
  })
  .on('registry.changed', async ctx => {
    let catalog: Catalog
    try {
      catalog = await readCatalog(ctx)
    } catch (error) {
      log('failed to refresh action catalog', error instanceof Error ? error.message : String(error))
      return
    }
    await broadcast(ctx, json({ kind: 'catalog', actions: publicActions(catalog), invalid: catalog.invalid }))
  })
  .command('rmt.macro.snapshot', async ctx => surfaceModel(ctx))
  .command('rmt.macro.save', async (ctx, params) => save(ctx, argsOf(params)))
  .command('rmt.macro.delete', async (ctx, params) => remove(ctx, argsOf(params)))
  .command('rmt.macro.run', async (ctx, params) => startRun(ctx, params))
  .command('rmt.macro.cancel', async (ctx, params) => cancelRun(ctx, argsOf(params)))

extension.run().catch(error => {
  log('fatal:', error instanceof Error ? error.message : String(error))
  process.exitCode = 1
})
