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

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

async function fixture() {
  const host = new TestHost()
  const basic = await host.startBasic()
  const source = await loadExtensionSource('rmt.macro.basic')
  host.setContributions(source.manifest, source.zh, source.en, true)
  const macro = await host.startMacro()
  return { host, basic, macro }
}

async function waitForBroadcast(host, predicate, timeout = 3000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const found = host.broadcasts.find(item => predicate(item.data))
    if (found) return found.data
    await sleep(15)
  }
  throw new Error(`timed out waiting for broadcast; got ${JSON.stringify(host.broadcasts.map(item => item.data?.kind))}`)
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
  assert.equal(macro.manifest.commands.find(command => command.id === 'rmt.macro.cancel').hidden, true)
  assert.ok(macro.manifest.commands.every(command => command.hidden === true), 'internal macro commands do not pollute the palette')
  const schema = await readJson(path.join(dist, 'rmt.macro', 'schema', 'action.json'))
  assert.deepEqual(schema.required, ['id', 'titleKey', 'command'])
})

test('macro domain opens independently and lists actions contributed by the basic pack', async () => {
  const { host, macro } = await fixture()
  try {
    const model = await host.openSurface()
    assert.equal(model.version, 2)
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
    assert.equal(saved.macro.revision, 1)
    const started = await host.invokeMacro('rmt.macro.run', { steps: saved.macro.steps, input: 'hello' })
    assert.equal(started.state, 'running')
    assert.match(started.taskId, /^run-[0-9a-f]{16}$/)
    const { final, events } = await host.waitForRun(started.runId)
    assert.equal(final.state, 'failed')
    assert.equal(final.ok, false)
    assert.equal(final.code, 'actionUnavailable')
    assert.equal(final.actionId, 'missing.action')
    assert.equal(final.step, 0)
    assert.ok(events.some(event => event.state === 'running'))
    const finished = host.taskEvents.filter(item => item.method === 'task.finish')
    assert.equal(finished.length, 1)
    assert.equal(finished[0].params.failed, true)
    assert.equal(finished[0].params.taskId, started.runId)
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
    assert.equal(saved.macro.revision, 1)
    assert.equal(saved.macros.length, 1)
    assert.deepEqual(saved.macro.steps, steps)
    const savedBroadcast = await waitForBroadcast(host, data =>
      data?.kind === 'state' && data.change?.kind === 'saved' && data.change.id === saved.macro.id)
    assert.equal(savedBroadcast.macros[0].revision, 1)
    assert.equal(typeof savedBroadcast.origin, 'string')

    const draftRun = await host.invokeMacro('rmt.macro.run', { steps: saved.macro.steps, input: '   hello\t\t world   ' })
    assert.equal(draftRun.state, 'running')
    const draftFinal = await host.waitForRun(draftRun.runId)
    assert.equal(draftFinal.final.state, 'completed')
    assert.equal(draftFinal.final.ok, true)
    assert.equal(draftFinal.final.output, 'DLROW OLLEH')
    assert.equal(draftFinal.final.steps, 4)
    assert.ok(draftFinal.events.some(event => event.state === 'running' && event.total === 4 && event.actionId === steps[0].actionId))
    assert.ok(host.routed.length >= 4)
    assert.ok(host.routed.every(call => call.from === 'rmt.macro' && call.params.command.startsWith('rmt.macro.basic.')))
    assert.ok(host.routed.every(call => typeof call.params._context === 'string' && call.params._context.length > 0))
    assert.ok(host.routed.every(call => call.params.args.config && typeof call.params.args.config === 'object'))
    const taskProgress = host.taskEvents.filter(item => item.method === 'task.progress')
    assert.ok(taskProgress.length >= 4)
    const taskFinish = host.taskEvents.filter(item => item.method === 'task.finish').at(-1)
    assert.equal(taskFinish.params.failed, undefined)
    assert.equal(taskFinish.params.cancelled, undefined)

    const savedRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: '  ab cd  ' })
    const savedFinal = await host.waitForRun(savedRun.runId)
    assert.equal(savedFinal.final.state, 'completed')
    assert.equal(savedFinal.final.output, 'DC BA')

    // Restart only the macro backend. The action backend and host storage stay alive.
    await macro.close()
    macro = await host.startMacro()
    const model = await host.openSurface('surface-2')
    assert.equal(model.macros.length, 1)
    assert.equal(model.macros[0].name, 'Greeting pipeline')
    assert.equal(model.macros[0].revision, 1)
    assert.deepEqual(model.macros[0].steps, steps)
    const restartedRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: '  x y  ' })
    const restartedFinal = await host.waitForRun(restartedRun.runId)
    assert.equal(restartedFinal.final.output, 'Y X')

    // Updating without the current revision is rejected; no state changes.
    const stale = await host.invokeMacro('rmt.macro.save', {
      macro: { ...saved.macro, name: 'Stale overwrite' },
      expectedRevision: 99,
    }).catch(error => error)
    assert.equal(stale.code, 'revisionConflict')
    const afterStale = await host.invokeMacro('rmt.macro.snapshot', {})
    assert.equal(afterStale.macros[0].name, 'Greeting pipeline')
    assert.equal(afterStale.macros[0].revision, 1)

    const updated = await host.invokeMacro('rmt.macro.save', {
      macro: { id: saved.macro.id, name: 'Renamed', description: 'second', steps: [{ actionId: 'rmt.macro.basic.action.uppercase' }] },
      expectedRevision: saved.macro.revision,
    })
    assert.equal(updated.macro.id, saved.macro.id)
    assert.equal(updated.macro.revision, 2)
    assert.equal(updated.macros.length, 1)
    assert.equal(updated.macro.name, 'Renamed')

    const deleteStale = await host.invokeMacro('rmt.macro.delete', { id: saved.macro.id, expectedRevision: 1 }).catch(error => error)
    assert.equal(deleteStale.code, 'revisionConflict')
    const deleted = await host.invokeMacro('rmt.macro.delete', { id: saved.macro.id, expectedRevision: updated.macro.revision })
    assert.deepEqual(deleted.macros, [])
    const deletedBroadcast = await waitForBroadcast(host, data => data?.kind === 'state' && data.change?.kind === 'deleted' && data.change.id === saved.macro.id)
    assert.deepEqual(deletedBroadcast.macros, [])
    const gone = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'abc' }).catch(error => error)
    assert.equal(gone.code, 'notFound')
  } finally {
    await host.stopAll()
  }
})

test('surface.save validates the draft snapshot and shares revision checks with commands', async () => {
  const { host } = await fixture()
  try {
    const created = await host.invokeMacro('rmt.macro.save', {
      macro: { name: 'Before close', description: '', steps: [] },
    })
    const id = created.macro.id
    const saved = await host.macro.call('surface.save', {
      surface: 'surface-close',
      view: 'rmt.macro.workspace',
      data: { v: 1, draft: { id, revision: 1, name: 'Saved on close', description: 'from snapshot', steps: [] } },
    })
    assert.equal(saved.macro.id, id)
    assert.equal(saved.macro.revision, 2)
    assert.equal(saved.macro.name, 'Saved on close')
    const broadcast = await waitForBroadcast(host, data =>
      data?.kind === 'state' && data.change?.kind === 'saved' && data.change.revision === 2)
    assert.equal(broadcast.macros[0].name, 'Saved on close')

    const stale = await host.macro.call('surface.save', {
      surface: 'surface-close',
      view: 'rmt.macro.workspace',
      data: { v: 1, draft: { id, revision: 1, name: 'Stale snapshot', description: '', steps: [] } },
    }).catch(error => error)
    assert.equal(stale.code, 'revisionConflict')
    const conflictBroadcast = await waitForBroadcast(host, data =>
      data?.kind === 'state' && data.change?.kind === 'conflict' && data.change.id === id)
    assert.equal(conflictBroadcast.macros[0].revision, 2)
    const model = await host.invokeMacro('rmt.macro.snapshot', {})
    assert.equal(model.macros[0].name, 'Saved on close')

    const malformed = await host.macro.call('surface.save', {
      surface: 'surface-close',
      view: 'rmt.macro.workspace',
      data: { v: 999, draft: {} },
    }).catch(error => error)
    assert.equal(malformed.code, 'invalid')
  } finally {
    await host.stopAll()
  }
})

test('legacy schema 1 storage is read with revision 1 and saved as schema 2', async () => {
  const host = new TestHost()
  try {
    host.storage.set('rmt.macro', new Map([['state', {
      version: 1,
      macros: [{ id: 'macro-legacy', name: 'Legacy macro', description: 'old', steps: [{ actionId: 'missing.action' }] }],
    }]]))
    await host.startMacro()
    const model = await host.openSurface()
    assert.equal(model.version, 2)
    assert.equal(model.macros.length, 1)
    assert.equal(model.macros[0].id, 'macro-legacy')
    assert.equal(model.macros[0].revision, 1)
    assert.equal(model.macros[0].description, 'old')
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: { id: 'macro-legacy', name: 'Migrated', description: 'new', steps: [] },
      expectedRevision: 1,
    })
    assert.equal(saved.macro.revision, 2)
    const persisted = host.storage.get('rmt.macro').get('state')
    assert.equal(persisted.version, 2)
    assert.equal(persisted.macros[0].revision, 2)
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
    const first = await waitForBroadcast(host, data => data?.kind === 'catalog')
    assert.equal(first.kind, 'catalog')
    assert.deepEqual(first.actions, [])
    assert.ok(host.broadcasts.some(item => item.view === 'rmt.macro.workspace'))
    const count = host.broadcasts.length

    const unavailableRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'hello' })
    const unavailable = await host.waitForRun(unavailableRun.runId)
    assert.equal(unavailable.final.state, 'failed')
    assert.equal(unavailable.final.code, 'actionUnavailable')
    assert.equal(unavailable.final.actionId, 'rmt.macro.basic.action.uppercase')

    host.setContributions(source.manifest, source.zh, source.en, true)
    await host.notifyChanged()
    const started = Date.now()
    let latest
    while (Date.now() - started < 3000) {
      const catalogs = host.broadcasts.slice(count).filter(item => item.data?.kind === 'catalog')
      if (catalogs.length) { latest = catalogs.at(-1).data; break }
      await sleep(20)
    }
    assert.ok(latest, 'restored catalog broadcast')
    assert.equal(latest.actions.length, 5)
    const repairedRun = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: 'hello' })
    const repaired = await host.waitForRun(repairedRun.runId)
    assert.equal(repaired.final.state, 'completed')
    assert.equal(repaired.final.output, 'HELLO')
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
    const snapshot = await host.macro.call('surface.save', {
      surface: 's', view: 'rmt.macro.workspace', data: { v: 1, draft: { name: 'No permission', description: '', steps: [] } },
    }).catch(error => error)
    assert.equal(snapshot.code, 'permissionDenied')
    const deleted = await host.invokeMacro('rmt.macro.delete', { id: 'macro-0000000000000000', expectedRevision: 1 }).catch(error => error)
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
    const started = await host.invokeMacro('rmt.macro.run', { macroId: broken.macro.id, input: 'hello' })
    const { final } = await host.waitForRun(started.runId)
    assert.equal(final.state, 'failed')
    assert.equal(final.code, 'actionFailed')
    assert.equal(final.actionId, 'rmt.macro.basic.action.uppercase')
    assert.equal(final.step, 0)
    assert.equal(final.detail, 'invalid')
    const taskFinish = host.taskEvents.filter(item => item.method === 'task.finish').at(-1)
    assert.equal(taskFinish.params.failed, true)
    const model = await host.invokeMacro('rmt.macro.snapshot', {})
    assert.equal(model.macros.length, 1)
    assert.equal(host.macro.exited, false)
  } finally {
    await host.stopAll()
  }
})

test('run reports progress, can be cancelled, and stops before the next action', async () => {
  const { host } = await fixture()
  try {
    const saved = await host.invokeMacro('rmt.macro.save', {
      macro: {
        name: 'Two slow steps', description: '',
        steps: [
          { actionId: 'rmt.macro.basic.action.trim' },
          { actionId: 'rmt.macro.basic.action.uppercase' },
        ],
      },
    })
    const original = host.basic.request.bind(host.basic)
    let calls = 0
    host.basic.request = async (method, params) => {
      if (method === 'command.execute') {
        calls++
        await sleep(260)
      }
      return original(method, params)
    }
    const started = await host.invokeMacro('rmt.macro.run', { macroId: saved.macro.id, input: '  hello  ' })
    await waitForBroadcast(host, data => data?.kind === 'run' && data.runId === started.runId && data.state === 'running')
    const cancelled = await host.invokeMacro('rmt.macro.cancel', { runId: started.runId })
    assert.equal(cancelled.cancelled, true)
    const { final, events } = await host.waitForRun(started.runId)
    assert.equal(final.state, 'cancelled')
    assert.equal(final.code, 'cancelled')
    assert.equal(final.ok, false)
    assert.ok(events.some(event => event.state === 'cancelling'))
    assert.equal(calls, 1, 'the second action must not start after cancellation')
    const taskFinish = host.taskEvents.filter(item => item.method === 'task.finish').at(-1)
    assert.equal(taskFinish.params.cancelled, true)
    assert.equal(taskFinish.params.taskId, started.runId)
    const noRun = await host.invokeMacro('rmt.macro.cancel', { runId: started.runId })
    assert.equal(noRun.cancelled, false)
    assert.equal(host.macro.exited, false)
  } finally {
    await host.stopAll()
  }
})

test('host task.cancel waits for the cooperative run to stop', async () => {
  const { host } = await fixture()
  try {
    const original = host.basic.request.bind(host.basic)
    host.basic.request = async (method, params) => {
      if (method === 'command.execute') await sleep(120)
      return original(method, params)
    }
    const started = await host.invokeMacro('rmt.macro.run', {
      steps: [{ actionId: 'rmt.macro.basic.action.uppercase' }], input: 'hello', name: 'Cancelable',
    })
    await waitForBroadcast(host, data => data?.kind === 'run' && data.runId === started.runId && data.state === 'running')
    const accepted = host.taskEvents.find(item => item.method === 'task.accept')
    assert.equal(accepted.params.name, 'Cancelable')
    const result = await host.macro.call('task.cancel', { taskId: started.runId })
    assert.equal(result.cancelled, true)
    const { final } = await host.waitForRun(started.runId)
    assert.equal(final.state, 'cancelled')
  } finally {
    await host.stopAll()
  }
})
