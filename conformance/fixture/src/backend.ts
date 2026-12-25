import process from 'node:process'
import { Extension, RpcError, type Context, type JsonObject, type JsonValue } from '@rmt/workbench-sdk'

const STORAGE_KEY = 'value'
const PAGE_ID = 'test.conformance.page'
const SNAPSHOT_VERSION = 1

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function text(value: unknown, code = 'invalid'): string {
  if (typeof value !== 'string') throw new RpcError(code)
  return value
}

async function readStored(ctx: Context): Promise<string> {
  const value = await ctx.get(STORAGE_KEY)
  return typeof value === 'string' ? value : ''
}

async function persist(ctx: Context, value: string): Promise<void> {
  // Test hook for the save-failure path; never needed by product extensions.
  if (value === '__FAIL_SAVE__') throw new RpcError('invalid')
  await ctx.set(STORAGE_KEY, value)
}

function draftValue(data: JsonValue | undefined): string {
  if (
    !isRecord(data) ||
    data.v !== SNAPSHOT_VERSION ||
    !isRecord(data.draft) ||
    typeof data.draft.value !== 'string'
  ) {
    throw new RpcError('invalid')
  }
  return data.draft.value
}

const extension = new Extension()
  .on('surface.open', async ctx => ({ value: await readStored(ctx) }) as unknown as JsonObject)
  .on('surface.save', async (ctx, params) => {
    const value = draftValue(params.data)
    await persist(ctx, value)
    await ctx.broadcast({ kind: 'state', value }, PAGE_ID)
    return { ok: true, value }
  })
  .command('test.conformance.set', async (ctx, params) => {
    const args = params.args
    if (!isRecord(args)) throw new RpcError('invalid')
    const value = text(args.value)
    await persist(ctx, value)
    await ctx.broadcast({ kind: 'state', value }, PAGE_ID)
    return { ok: true, value }
  })
  // Test-only macro action used by the real-host task/cancel E2E. It never
  // touches product data and is compiled only into the conformance fixture.
  .command('test.conformance.slow', async (_ctx, params) => {
    const args = params.args
    if (!isRecord(args) || typeof args.input !== 'string') throw new RpcError('invalid')
    const config = isRecord(args.config) ? args.config : {}
    const requested = typeof config.delayMs === 'number' && Number.isFinite(config.delayMs) ? config.delayMs : 1200
    const delayMs = Math.max(0, Math.min(3000, requested))
    await new Promise(resolve => setTimeout(resolve, delayMs))
    return { output: args.input }
  })

extension.run().catch(error => {
  console.error('[test.conformance]', error instanceof Error ? error.message : String(error))
  process.exitCode = 1
})
