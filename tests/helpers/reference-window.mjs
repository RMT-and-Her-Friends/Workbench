import {createMacroStore,macroFile} from './plugin-data.mjs'
import {trustFixtureMacro} from './windows.mjs'
// Isolated Windows profile shared by the two macro reference suites.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { launch, reviewShot } from './windows.mjs'

const macro = (id, name, steps) => ({ kind: 'macro', id, name, steps })
const role = name => '[data-role=' + name + ']'
const row = id => '[data-macro-id=' + id + ']'
const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'

async function isolated(items, test, historical) {
  const socket = createServer()
  await new Promise((resolve, reject) => socket.once('error', reject).listen(0, '127.0.0.1', resolve))
  const { port } = socket.address()
  await new Promise(resolve => socket.close(resolve))
  const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-reference-'))
  const file = path.join(createMacroStore(home),'library.json')
  let app
  try {
    await mkdir(path.dirname(file))
    await writeFile(file, JSON.stringify({ version: 1, items }))
    if (historical) {
      const versions = path.join(path.dirname(file),'versions')
      await mkdir(versions)
      const raw = JSON.stringify({version:1,items:historical})
      const hash = createHash('sha256').update(raw).digest('hex')
      await writeFile(path.join(versions,(BigInt(Date.now())*1000000n).toString(16)+'-1-0-bulk-'+hash+'.json'),raw)
    }
    const disk = async () => JSON.parse(await readFile(macroFile(home,'library.json'), 'utf8'))
    const book = async () => Object.fromEntries((await disk()).items.map(m => [m.id, m]))
    app = await launch({ home, port })
    let { main } = app
    const ui = expr => main.eval(expr)
    const wait = expr => main.wait(expr)
    async function click(selector) {
      const node = el(selector)
      await wait(node + '?.getClientRects().length && !' + node + '.disabled && !' + node + '.closest("[inert]")')
      await ui(node + '.click();true')
    }
    async function select(id) {
      await click(row(id))
      await ui(el(row(id)) + '.focus();true')
    }
    async function ctrl(key) {
      const code = key.toUpperCase()
      for (const type of ['rawKeyDown', 'keyUp']) {
        await main.send('Input.dispatchKeyEvent', { type, key, code: 'Key' + code, modifiers: 2, windowsVirtualKeyCode: code.charCodeAt(0) })
      }
    }
    async function observe() {
      await wait(el(role('home-macro-new')) + '?.disabled === false')
      await ui(`import('./protocol.js').then(({runtimeEvents}) => {
        const timers = new Set()
        window.timed = []
        runtimeEvents.addEventListener('macro.started', ({detail}) => { timers.add(detail.id) })
        runtimeEvents.addEventListener('macro.done', ({detail}) => {
          if(timers.delete(detail.id)) window.timed.push(detail)
          else window.referenceDone = detail
        })
      })`)
    }
    await observe()
    async function restart() {
      await app.close()
      app = await launch({ home, port })
      main = app.main
      await observe()
    }
    async function run(id) {
      await select(id)
      await ui('window.referenceDone = null')
      await trustFixtureMacro(ui,id)
      await click(role('macro-run'))
      const done = await wait('window.referenceDone')
      assert.ok(!done.error && !done.cancelled && !done.timedOut, id + ' ' + JSON.stringify(done))
      if (done.returned) return JSON.parse(done.returnValue)
    }
    const shot = name => reviewShot(app, name)
    return await test({ main, ui, wait, click, select, ctrl, run, book, disk, restart, shot, file:macroFile(home,'library.json') })
  } finally {
    try { await app?.close() }
    finally { await rm(home, { recursive: true, force: true, maxRetries: 8, retryDelay: 200 }) }
  }
}

export { isolated, macro, role, row, el }
