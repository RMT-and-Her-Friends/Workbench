import { Extension, RpcError } from '../../dist/index.js'

const seen = []
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

const extension = new Extension()
  .on('activate', async ctx => ({ hostApi: ctx.init.hostApi }))
  .command('test.echo', async (_ctx, p) => ({ args: p.args ?? null, caller: p.caller ?? null }))
  .command('test.slow', async (_ctx, p) => {
    const ms = Number(p.args?.ms) || 80
    await sleep(ms)
    return { waited: ms }
  })
  .command('test.outgoing', async ctx => {
    const stored = await ctx.get('greeting')
    const other = await ctx.call('command.execute', { command: 'other.cmd', args: { x: 1 } })
    const accepted = await ctx.acceptTask('local-1', 'demo', false)
    await ctx.progress('local-1', { percent: 50 })
    await ctx.finish('local-1', { done: true })
    return { stored, other, accepted, operation: ctx.operation }
  })
  .command('test.fail', async () => {
    throw new RpcError('permissionDenied', 'missing-grant')
  })
  .command('test.boom', async () => {
    throw new Error('secret stack should stay on stderr')
  })
  .command('test.wait', async ctx => {
    if (ctx.cancelled) throw new RpcError('cancelled')
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(() => resolve({ finished: true }), 3000)
      ctx.signal.addEventListener('abort', () => {
        clearTimeout(timer)
        reject(new RpcError('cancelled'))
      }, { once: true })
    })
  })
  .command('test.seen', async () => ({ seen }))
  .command('test.broadcast', async ctx => {
    await ctx.broadcast({ x: 1 })
    await ctx.broadcast({ x: 2 }, 'author.view')
    return { sent: true }
  })
  .command('test.outcomes', async ctx => {
    await ctx.finish('local-done', { done: true })
    await ctx.finish('local-failed', { reason: 'bad' }, 'failed')
    await ctx.finish('local-cancelled', { stopped: true }, 'cancelled')
    return { sent: true }
  })
  .on('registry.changed', async (_ctx, p) => {
    seen.push(p.revision)
  })

await extension.run()
