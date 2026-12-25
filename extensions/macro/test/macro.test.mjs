import test from 'node:test'
import assert from 'node:assert/strict'
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import path from 'node:path'
import {
  TestHost,
  basicExecutable,
  dist,
  executable,
  loadExtensionSource,
  readJson,
  root,
} from './harness.mjs'

async function fixture() {
  const host = new TestHost()
  const basic = await host.startBasic()
  const source = await loadExtensionSource('rmt.macro.basic')
  host.setContributions(source.manifest, source.zh, source.en, true)
  const macro = await host.startMacro()
  return { host, basic, macro }
}

function textFiles(dir) {
  const result = []
  if (!existsSync(dir)) return result
  for (const name of readdirSync(dir)) {
    const file = path.join(dir, name)
    const info = statSync(file)
    if (info.isDirectory()) result.push(...textFiles(file))
    else if (/\.(rs|js|mjs|ts|json|html|css|toml)$/.test(name)) result.push(file)
  }
  return result
}

test('workbench core stays free of macro business or naming', () => {
  const core = [
    path.join(root, 'src'),
    path.join(root, 'ui'),
    path.join(root, 'resources'),
    path.join(root, 'sdk', 'src'),
    path.join(root, 'sdk', 'workbench.js'),
  ]
  const files = core.flatMap(item => statSync(item).isDirectory() ? textFiles(item) : [item])
  assert.ok(files.length > 30, 'core source coverage')
  for (const file of files) {
    const source = readFileSync(file, 'utf8')
    assert.equal(/rmt\.macro|宏|macro system/i.test(source), false, `macro business leaked into ${path.relative(root, file)}`)
  }
})

test('release layout is complete and dictionaries have matching keys', async () => {
  assert.ok(existsSync(executable), 'macro backend is built')
  assert.ok(existsSync(basicExecutable), 'basic action backend is built')
  for (const id of ['rmt.macro', 'rmt.macro.basic']) {
    const source = await loadExtensionSource(id)
    assert.equal(source.manifest.id, id)
    assert.equal(source.manifest.protocol, 2)
    assert.deepEqual(Object.keys(source.zh).sort(), Object.keys(source.en).sort(), `${id} dictionaries`)
  }
  const macro = await loadExtensionSource('rmt.macro')
  assert.ok(macro.manifest.pages[0].ui, 'macro page has a UI entry')
  assert.ok(existsSync(path.join(dist, 'rmt.macro', 'ui', 'index.html')))
  assert.ok(existsSync(path.join(dist, 'rmt.macro', 'ui', 'app.js')))
  assert.ok(existsSync(path.join(dist, 'rmt.macro', 'ui', 'workbench.js')))
  assert.equal(macro.manifest.extensionPoints[0].id, 'rmt.macro.actions')
  const schema = await readJson(path.join(dist, 'rmt.macro', 'schema', 'action.json'))
  assert.deepEqual(schema.required, ['id', 'titleKey', 'command'])
})

test('macro domain opens independently and lists actions contributed by the basic pack', async () => {
  const { host, macro } = await fixture()
  try {
    const model = await host.openSurface()
    assert.equal(model.canPersist, true)
    assert.deepEqual(model.macros, [])
    assert.deepEqual(model.actions.map(action => action.id), [
      'rmt.macro.basic.action.uppercase',
      'rmt.macro.basic.action.lowercase',
      'rmt.macro.basic.action.trim',
      'rmt.macro.basic.action.collapse',
      'rmt.macro.basic.action.reverse',
    ])
    const upper = model.actions[0]
    assert.equal(upper.title['zh-CN'], '转为大写')
    assert.equal(upper.title.en, 'Uppercase')
    assert.equal(model.invalid.length, 0)
    assert.ok(macro.calls.some(call => call.method === 'points.list' && call.params.point === 'rmt.macro.actions'))
  } finally {
    await host.stopAll()
  }
})

test('macro domain stays usable when no action extension is installed', async () => {
  const host = new TestHost()
  try {
    await host.startMacro()
    const model = await host.openSurface()
    assert.deepEqual(model.actions, [])
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Solo macro', description: '', steps: [{ actionId: 'missing.action' }] },
    })
    assert.equal(saved.macro.name, 'Solo macro')
    const result = await host.invokeMacro('rmt.macro.run', { steps: saved.macro.steps, input: 'hello' })
    assert.deepEqual(result, {
      ok: false, code: 'actionUnavailable', actionId: 'missing.action', step: 0,
    })
  } finally {
    await host.stopAll()
  }
})

test('save, run through a contributed action command, persist across restart and delete', async () => {
  const { host } = await fixture()
  let macro = host.macro
  try {
    const steps = [
      { actionId: 'rmt.macro.basic.action.trim' },
      { actionId: 'rmt.macro.basic.action.collapse' },
      { actionId: 'rmt.macro.basic.action.uppercase' },
      { actionId: 'rmt.macro.basic.action.reverse' },
    ]
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Greeting pipeline', description: 'Normalizes greetings', steps },
    })
    assert.match(saved.macro.id, /^macro-[0-9a-f]{16}$/)
    assert.equal(saved.macros.length, 1)
    assert.deepEqual(saved.macro.steps, steps)

    const draftRun = await host.invokeMacro('rmt.macro.run', { steps: saved.macro.steps, input: '   hello\t\t world   ' })
    assert.deepEqual(draftRun, { ok: true, output: 'DLROW OLLEH', steps: 4 })
    const savedRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: '  ab cd  ' })
    assert.deepEqual(savedRun, { ok: true, output: 'DC BA', steps: 4 })
    assert.ok(host.routed.length >= 8)
    assert.ok(host.routed.every(call => call.from === 'rmt.macro' && call.params.command.startsWith('rmt.macro.basic.')))
    assert.ok(host.routed.every(call => typeof call.params._context === 'string' && call.params._context.length > 0))
    assert.ok(host.routed.every(call => call.params.args.config && typeof call.params.args.config === 'object'))

    // Restart only the macro backend. The action backend and host storage stay alive.
    await macro.close()
    macro = await host.startMacro()
    const model = await host.openSurface('surface-2')
    assert.equal(model.macros.length, 1)
    assert.equal(model.macros[0].name, 'Greeting pipeline')
    assert.deepEqual(model.macros[0].steps, steps)
    const restartedRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: '  x y  ' })
    assert.deepEqual(restartedRun, { ok: true, output: 'Y X', steps: 4 })

    const updated = await host.invokeMacro('rmt.macro.save', {
      macro: { ...saved.macro, name: 'Renamed', steps: [{ actionId: 'rmt.macro.basic.action.uppercase' }] },
    })
    assert.equal(updated.macro.id, saved.macro.id)
    assert.equal(updated.macros.length, 1)
    assert.equal(updated.macro.name, 'Renamed')

    const deleted = await host.invokeMacro('rmt.macro.delete', { id: saved.macro.id })
    assert.deepEqual(deleted.macros, [])
    const gone = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'abc' }).catch(error => error)
    assert.equal(gone.code, 'notFound')
  } finally {
    await host.stopAll()
  }
})

test('registry changes push a catalog patch and removal degrades to a clear run failure', async () => {
  const { host } = await fixture()
  try {
    const source = await loadExtensionSource('rmt.macro.basic')
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Upper', description: '', steps: [{ actionId: 'rmt.macro.basic.action.uppercase' }] },
    })
    await host.openSurface('surface-live')
    host.setContributions(source.manifest, source.zh, source.en, false)
    await host.notifyChanged()
    const update = host.macro.updates.find(item => item.surface === 'surface-live')
    assert.ok(update, 'macro backend pushed surface.update')
    assert.equal(update.data.kind, 'catalog')
    assert.deepEqual(update.data.actions, [])

    const unavailable = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'hello' })
    assert.deepEqual(unavailable, {
      ok: false, code: 'actionUnavailable', actionId: 'rmt.macro.basic.action.uppercase', step: 0,
    })

    host.setContributions(source.manifest, source.zh, source.en, true)
    await host.notifyChanged()
    const updates = host.macro.updates.filter(item => item.surface === 'surface-live')
    assert.ok(updates.length >= 2)
    assert.equal(updates.at(-1).data.actions.length, 5)
    const repaired = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'hello' })
    assert.deepEqual(repaired, { ok: true, output: 'HELLO', steps: 1 })

    host.macro.notify('surface.close', { surface: 'surface-live' })
    await new Promise(resolve => setTimeout(resolve, 50))
    host.setContributions(source.manifest, source.zh, source.en, false)
    await host.notifyChanged()
    assert.equal(host.macro.updates.filter(item => item.surface === 'surface-live').length, updates.length)
  } finally {
    await host.stopAll()
  }
})

test('without storage grant the domain still opens but mutations are denied', async () => {
  const host = new TestHost()
  try {
    await host.startMacro({ grants: [] })
    const model = await host.openSurface()
    assert.equal(model.canPersist, false)
    assert.deepEqual(model.macros, [])
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Cannot persist', description: '', steps: [] },
    }).catch(error => error)
    assert.equal(saved.code, 'permissionDenied')
    const deleted = await host.invokeMacro('rmt.macro.delete', { id: 'macro-0000000000000000' }).catch(error => error)
    assert.equal(deleted.code, 'permissionDenied')
  } finally {
    await host.stopAll()
  }
})

test('action failure is contained and reported without crashing the macro backend', async () => {
  const { host } = await fixture()
  try {
    const broken = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Bad step', description: '', steps: [{ actionId: 'rmt.macro.basic.action.uppercase' }] },
    })
    // Route a contributing command to a fresh extension that returns an error.
    host.routed.length = 0
    const original = host.basic.request.bind(host.basic)
    let failNext = true
    host.basic.request = async (method, params) => {
      if (failNext && method === 'command.execute') {
        failNext = false
        return { ok: false, error: { code: -32000, message: 'invalid' } }
      }
      return original(method, params)
    }
    const failed = await host.invokeMacro('rmt.macro.run', { macroId: broken.macro.id, input: 'hello' })
    assert.deepEqual(failed, {
      ok: false, code: 'actionFailed', actionId: 'rmt.macro.basic.action.uppercase', step: 0, detail: 'invalid',
    })
    const model = await host.invokeMacro('rmt.macro.snapshot', {})
    assert.equal(model.macros.length, 1)
    assert.equal(host.macro.exited, false)
  } finally {
    await host.stopAll()
  }
})
