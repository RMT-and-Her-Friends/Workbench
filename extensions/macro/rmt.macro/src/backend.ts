import process from 'node:process'
import { Extension, RpcError, type Context, type JsonObject, type JsonValue } from '@rmt/workbench-sdk'

const POINT = 'rmt.macro.actions'
const STORAGE_KEY = 'state'
const STORAGE_VERSION = 1
const MAX_MACROS = 64
const MAX_STEPS = 32
const MAX_NAME = 80
const MAX_DESCRIPTION = 500
const MAX_ACTION_ID = 128
const MAX_STATE_BYTES = 200 * 1024
const MAX_OUTPUT_CHARS = 200_000
const DICTIONARY = ['zh-CN', 'en'] as const

type TitleMap = Record<string, string>

interface MacroStep {
  actionId: string
  config?: JsonObject
}

interface Macro {
  id: string
  name: string
  description: string
  steps: MacroStep[]
}

interface StoredState {
  version: 1
  macros: Macro[]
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

interface MacroInput {
  id?: string
  name: string
  description: string
  steps: MacroStep[]
}

let store: StoredState | undefined
let loading: Promise<StoredState> | undefined
let mutation: Promise<unknown> = Promise.resolve()
const surfaces = new Set<string>()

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

function storedMacro(value: unknown): Macro | null {
  try {
    if (!isRecord(value)) return null
    if (typeof value.id !== 'string' || !value.id || value.id.length > 80) return null
    const input = validateMacro(value)
    return { id: value.id, name: input.name, description: input.description, steps: input.steps }
  } catch {
    return null
  }
}

function decodeState(raw: unknown): StoredState {
  if (raw === null || raw === undefined) return emptyState()
  if (!isRecord(raw) || raw.version !== STORAGE_VERSION || !Array.isArray(raw.macros)) {
    log('stored state has an unsupported shape; starting with an empty view')
    return emptyState()
  }
  const macros: Macro[] = []
  const ids = new Set<string>()
  for (const item of raw.macros) {
    const macro = storedMacro(item)
    if (macro && !ids.has(macro.id) && macros.length < MAX_MACROS) {
      ids.add(macro.id)
      macros.push(macro)
    }
  }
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

function newMacroId(state: StoredState): string {
  for (;;) {
    const bytes = new Uint8Array(8)
    if (globalThis.crypto?.getRandomValues) globalThis.crypto.getRandomValues(bytes)
    else for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256)
    const id = 'macro-' + Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
    if (!state.macros.some(macro => macro.id === id)) return id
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

function argsOf(params: JsonObject): JsonValue | undefined {
  return params.args
}

async function save(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  if (!isRecord(args) || !('macro' in args)) throw new RpcError('invalid')
  const input = validateMacro(args.macro)
  if (!canPersist(ctx)) throw new RpcError('permissionDenied')
  return serial(async () => {
    const current = await getStore(ctx)
    let saved: Macro
    let next: StoredState
    if (input.id !== undefined) {
      const index = current.macros.findIndex(macro => macro.id === input.id)
      if (index < 0) throw new RpcError('notFound')
      saved = { id: input.id, name: input.name, description: input.description, steps: input.steps }
      const macros = current.macros.slice()
      macros[index] = saved
      next = { version: STORAGE_VERSION, macros }
    } else {
      if (current.macros.length >= MAX_MACROS) throw new RpcError('stateTooLarge')
      saved = { id: newMacroId(current), name: input.name, description: input.description, steps: input.steps }
      next = { version: STORAGE_VERSION, macros: [...current.macros, saved] }
    }
    await commit(ctx, next)
    return json({ macro: saved, macros: next.macros, canPersist: true })
  })
}

async function remove(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  if (!isRecord(args) || typeof args.id !== 'string' || !args.id) throw new RpcError('invalid')
  if (!canPersist(ctx)) throw new RpcError('permissionDenied')
  const id = args.id
  return serial(async () => {
    const current = await getStore(ctx)
    if (!current.macros.some(macro => macro.id === id)) throw new RpcError('notFound')
    const next: StoredState = { version: STORAGE_VERSION, macros: current.macros.filter(macro => macro.id !== id) }
    await commit(ctx, next)
    return json({ macros: next.macros })
  })
}

async function run(ctx: Context, args: JsonValue | undefined): Promise<JsonValue> {
  if (!isRecord(args)) throw new RpcError('invalid')
  if (typeof args.input !== 'string') throw new RpcError('invalid')
  let steps: MacroStep[]
  if (Array.isArray(args.steps)) {
    const parsed = parseSteps(args.steps)
    if (!parsed) throw new RpcError('invalid')
    steps = parsed
  } else if (typeof args.macroId === 'string') {
    const state = await getStore(ctx)
    const macro = state.macros.find(item => item.id === args.macroId)
    if (!macro) throw new RpcError('notFound')
    steps = macro.steps
  } else {
    throw new RpcError('invalid')
  }
  if (!steps.length || steps.some(step => !step.actionId)) return json({ ok: false, code: 'invalidInput' })

  const catalog = await readCatalog(ctx)
  let current = args.input
  for (let index = 0; index < steps.length; index++) {
    const step = steps[index] as MacroStep
    const action = catalog.actions.find(candidate => candidate.id === step.actionId)
    if (!action) return json({ ok: false, code: 'actionUnavailable', actionId: step.actionId, step: index })
    let result: JsonValue
    try {
      result = await ctx.call('command.execute', {
        command: action.command,
        args: { input: current, config: json(step.config ?? {}) },
      })
    } catch (error) {
      const detail = error instanceof RpcError ? error.code : 'extensionError'
      return json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail })
    }
    if (!isRecord(result) || typeof result.output !== 'string') {
      return json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail: 'invalidOutput' })
    }
    current = result.output
    if (current.length > MAX_OUTPUT_CHARS) {
      return json({ ok: false, code: 'actionFailed', actionId: step.actionId, step: index, detail: 'outputTooLarge' })
    }
  }
  return json({ ok: true, output: current, steps: steps.length })
}

const extension = new Extension()
  .on('surface.open', async (ctx, params) => {
    const surface = params.surface
    if (typeof surface === 'string' && surface) surfaces.add(surface)
    return surfaceModel(ctx)
  })
  .on('surface.close', async (_ctx, params) => {
    if (typeof params.surface === 'string') surfaces.delete(params.surface)
  })
  .on('registry.changed', async ctx => {
    if (!surfaces.size) return
    let catalog: Catalog
    try {
      catalog = await readCatalog(ctx)
    } catch (error) {
      log('failed to refresh action catalog', error instanceof Error ? error.message : String(error))
      return
    }
    const patch = json({ kind: 'catalog', actions: publicActions(catalog), invalid: catalog.invalid })
    for (const surface of [...surfaces]) {
      try {
        await ctx.update(surface, patch)
      } catch {
        surfaces.delete(surface)
      }
    }
  })
  .command('rmt.macro.snapshot', async ctx => surfaceModel(ctx))
  .command('rmt.macro.save', async (ctx, params) => save(ctx, argsOf(params)))
  .command('rmt.macro.delete', async (ctx, params) => remove(ctx, argsOf(params)))
  .command('rmt.macro.run', async (ctx, params) => run(ctx, argsOf(params)))

extension.run().catch(error => {
  log('fatal:', error instanceof Error ? error.message : String(error))
  process.exitCode = 1
})
