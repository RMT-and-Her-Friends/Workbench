// All launches use the shipping AI desktop and disposable storage. Only the
// elected owner may create a WebView, including when its wake channel is busy.
import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {
  Cdp, getTargets, launch, nativeWindow, setValue, startProcess, until,
  waitTarget, windowEndpoint, withBlockedEndpoint,
} from './windows.mjs'

const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-ai-single-'))
const other = path.join(home, 'unused-profile')
const children = new Set()
const composer = '[data-role="composer"]'
const draft = '记住这段尚未发送的文字'
const isDesktop = target => target.type === 'page' && target.url.includes('rmt.localhost')
const endpoint = () => readFile(windowEndpoint, 'utf8')
let app

function start(port, storage = home) {
  const run = startProcess({ home: storage, port })
  children.add(run)
  run.exit.then(() => children.delete(run))
  return run
}

async function expectExit(run, success = true) {
  await until('secondary launcher exits', () => !children.has(run), 8500)
  const { code, signal } = await run.exit
  assert.equal(signal, null, run.logs.stderr)
  assert.notEqual(code, null, run.logs.stderr)
  assert.equal(code === 0, success, 'unexpected launcher exit ' + code + ': ' + run.logs.stderr)
}

async function expectWindow(run, state) {
  await until('native AI window is ' + state, () => {
    assert.equal(run.child.exitCode, null)
    assert.equal(nativeWindow(run), state)
    return true
  })
  assert.equal((await getTargets(run.port)).filter(isDesktop).length, 1, 'one WebView for the original process')
  assert.ok(!existsSync(other), 'a duplicate launch must not create a second profile')
}

async function coldStart() {
  const launches = Array.from({ length: 6 }, (_, i) => start(9390 + i))
  let winner, target
  try {
    await until('one primary after simultaneous launches', () => children.size <= 1)
    assert.equal(children.size, 1, 'all six launchers exited')
    winner = [...children][0]
    await Promise.all(launches.filter(run => run !== winner).map(run => expectExit(run)))
    target = await waitTarget(winner.port, isDesktop)
  } catch (error) {
    for (const {port,child,logs} of launches) {
      console.error('launcher',port,child.signalCode ?? child.exitCode ?? 'running',logs.stderr.trim())
    }
    throw error
  }
  const page = await Cdp.open(target.webSocketDebuggerUrl)
  try {
    await page.wait(`document.documentElement.dataset.ready === 'true' && !!document.querySelector('${composer}')`)
    await expectWindow(winner, 'visible')
  } finally {
    page.close()
  }

  // Simulate a crash of our own isolated process. Its stale endpoint must be
  // replaced by the next owner without requiring a manual profile cleanup.
  const previous = await endpoint()
  assert.ok(winner.child.kill())
  await winner.exit
  assert.ok(await endpoint() === previous, 'crash leaves the previous endpoint in place')
  app = await launch({ home, port: 9396 })
  assert.ok(await endpoint() !== previous, 'new owner must replace the stale endpoint')
  await expectWindow(app, 'visible')
  console.log('PASS six simultaneous starts elected one AI window and restart recovered from a stale endpoint')
}

async function wakeExisting() {
  const token = await endpoint()
  await setValue(app.main, composer, draft)
  const wake = async (storage = home) => {
    await expectExit(start(9397, storage))
    assert.ok(await endpoint() === token, 'activation must keep the original owner')
    await expectWindow(app, 'visible')
    assert.equal(await app.main.eval(`document.querySelector('${composer}').value`), draft)
  }
  await wake()
  await app.main.eval(`document.querySelector('.window-controls button[aria-label="最小化"]').click(); true`)
  await expectWindow(app, 'minimized')
  await wake()
  await wake(other)
  console.log('PASS repeated launch and an alternate data path restored the original AI window and preserved its draft')

  await withBlockedEndpoint(async () => {
    await Promise.all([home, other].map((storage, index) => expectExit(start(9397 + index, storage), false)))
    await expectWindow(app, 'visible')
  })
  await wake()
  console.log('PASS blocked activation did not open a second desktop, later activation succeeded')
}

async function closeOwner() {
  const result = await app.close()
  app = undefined
  assert.equal(result?.code, 0, 'clean desktop exit')
  assert.ok(!existsSync(windowEndpoint), 'clean exit removed the endpoint')
}

try {
  for (let port = 9390; port <= 9399; port++) {
    assert.equal((await getTargets(port)).length, 0, 'test debugging port is occupied: ' + port)
  }
  await coldStart()
  await wakeExisting()
  await closeOwner()
  app = await launch({ home, port: 9399 })
  await expectWindow(app, 'visible')
  await expectExit(start(9397))
  await expectWindow(app, 'visible')
  await closeOwner()
  console.log('PASS normal restart acquired the per-user gate and still allowed only one desktop')
} finally {
  const live = [...children]
  for (const { child } of live) if (child.exitCode === null && !child.killed) child.kill()
  await Promise.allSettled(live.map(run => run.exit))
  await app?.close(false).catch(() => {})
  await rm(home, { recursive: true, force: true, maxRetries: 15, retryDelay: 300 })
}
