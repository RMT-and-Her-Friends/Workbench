import test from 'node:test'
import assert from 'node:assert/strict'
import {
  createDraftSession,
  readDraftSnapshot,
  DraftSession,
  DRAFT_SNAPSHOT_VERSION,
} from '../dist/index.js'

function fakeApi({ state = null, failSnapshot = false } = {}) {
  const calls = []
  const api = {
    view: 'test.editor',
    state,
    dirty: false,
    model: null,
    environment: {
      lang: 'en', texts: {}, theme: 'dark', variables: {}, palette: 'Ctrl+P',
      primary: 'Ctrl', density: 'standard', visible: true, width: 800, height: 600,
    },
    events: new EventTarget(),
    calls,
    async snapshot(data, dirty = false) {
      calls.push({ data: JSON.parse(JSON.stringify(data)), dirty })
      if (failSnapshot) throw new Error('snapshotQuota')
    },
    async dispatch() { return null },
    async command() { return null },
  }
  return api
}

test('draft session restores a valid snapshot and ignores unrelated state', () => {
  const api = fakeApi({ state: { v: DRAFT_SNAPSHOT_VERSION, draft: { name: 'restored', steps: [] } } })
  assert.deepEqual(readDraftSnapshot(api.state, draft => draft), { name: 'restored', steps: [] })
  const restored = createDraftSession(api, {
    create: () => ({ name: '', steps: [] }),
    restore: state => readDraftSnapshot(state, encoded => encoded),
  })
  assert.equal(restored.draft.name, 'restored')
  assert.equal(restored.dirty, false)
  const fresh = createDraftSession(fakeApi({ state: { v: 99 } }), {
    create: () => ({ name: 'new', steps: [] }),
    restore: state => readDraftSnapshot(state, encoded => encoded),
  })
  assert.equal(fresh.draft.name, 'new')
})

test('update notifies the workbench immediately with dirty=true and markSaved clears it', async () => {
  const api = fakeApi()
  const drafts = createDraftSession(api, {
    create: () => ({ name: '', count: 0 }),
    encode: draft => ({ name: draft.name, count: draft.count }),
  })
  await drafts.update({ name: 'first', count: 1 })
  assert.equal(drafts.dirty, true)
  assert.deepEqual(api.calls.at(-1), {
    data: { v: DRAFT_SNAPSHOT_VERSION, draft: { name: 'first', count: 1 } }, dirty: true,
  })
  await drafts.update(current => ({ ...current, count: 2 }))
  assert.equal(drafts.draft.count, 2)
  assert.deepEqual(api.calls.at(-1).data.draft, { name: 'first', count: 2 })
  assert.equal(api.calls.at(-1).dirty, true)

  await drafts.markSaved()
  assert.equal(drafts.dirty, false)
  assert.deepEqual(api.calls.at(-1), {
    data: { v: DRAFT_SNAPSHOT_VERSION, draft: { name: 'first', count: 2 } }, dirty: false,
  })
  // Editing back to the saved content is clean again and tells the workbench.
  await drafts.update({ name: 'first', count: 2 })
  assert.equal(drafts.dirty, false)
  assert.equal(api.calls.at(-1).dirty, false)
})

test('markSaved can adopt a normalized authoritative value and reset discards local edits', async () => {
  const api = fakeApi()
  const drafts = new DraftSession(api, {
    create: () => ({ name: '', revision: 0 }),
  })
  await drafts.update({ name: ' edited ', revision: 0 })
  await drafts.markSaved({ name: 'edited', revision: 1 })
  assert.deepEqual(drafts.snapshot.draft, { name: 'edited', revision: 1 })
  assert.equal(drafts.dirty, false)
  await drafts.update({ name: 'unsaved', revision: 1 })
  assert.equal(drafts.dirty, true)
  await drafts.reset({ name: 'edited', revision: 1 })
  assert.equal(drafts.dirty, false)
  assert.deepEqual(drafts.draft, { name: 'edited', revision: 1 })
  assert.equal(api.calls.at(-1).dirty, false)
})

test('update clones its input so later caller mutation does not silently change the draft', async () => {
  const api = fakeApi()
  const drafts = createDraftSession(api, { create: () => ({ items: [] }) })
  const next = { items: ['a'] }
  await drafts.update(next)
  next.items.push('b')
  assert.deepEqual(drafts.draft, { items: ['a'] })
  assert.equal(drafts.dirty, true)
})

test('snapshot failures are propagated to the caller', async () => {
  const api = fakeApi({ failSnapshot: true })
  const drafts = createDraftSession(api, { create: () => ({ value: 0 }) })
  await assert.rejects(drafts.update({ value: 1 }), /snapshotQuota/)
  await assert.rejects(drafts.markSaved(), /snapshotQuota/)
  // Local value is still available for the UI to recover, but no false clean state is implied.
  assert.equal(drafts.draft.value, 1)
})

test('a newer edit made while markSaved is in flight stays dirty', async () => {
  let release
  const calls = []
  const api = fakeApi()
  api.snapshot = async (data, dirty) => {
    calls.push({ data, dirty })
    if (dirty === false) await new Promise(resolve => { release = resolve })
  }
  const drafts = createDraftSession(api, { create: () => ({ value: 0 }) })
  await drafts.update({ value: 1 })
  const saving = drafts.markSaved({ value: 1 })
  await Promise.resolve()
  const later = drafts.update({ value: 2 })
  release()
  await saving
  await later
  assert.equal(drafts.dirty, true)
  assert.deepEqual(drafts.draft, { value: 2 })
  assert.deepEqual(calls.map(call => call.dirty), [true, false, true])
})

test('a restored dirty snapshot keeps dirty against the authoritative baseline', async () => {
  const api = fakeApi({
    state: { v: DRAFT_SNAPSHOT_VERSION, draft: { id: 'm1', name: 'local edit', saved: 'remote' } },
  })
  api.dirty = true
  const drafts = createDraftSession(api, {
    create: () => ({ id: 'm1', name: '', saved: 'remote' }),
    restore: state => readDraftSnapshot(state, encoded => encoded),
    baseline: draft => ({ ...draft, name: draft.saved }),
  })
  assert.equal(drafts.draft.name, 'local edit')
  assert.equal(drafts.dirty, true)
  await drafts.update({ id: 'm1', name: 'remote', saved: 'remote' })
  assert.equal(drafts.dirty, false)
  assert.equal(api.calls.at(-1).dirty, false)
  await drafts.reset({ id: 'm1', name: 'remote', saved: 'remote' })
  assert.equal(drafts.dirty, false)
})
