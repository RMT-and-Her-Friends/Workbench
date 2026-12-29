import {test} from 'node:test'
import assert from 'node:assert/strict'
import {EventEmitter} from 'node:events'
import {mkdtempSync, mkdirSync, readdirSync, rmSync, symlinkSync, writeFileSync, readFileSync, realpathSync, utimesSync} from 'node:fs'
import {join} from 'node:path'
import {tmpdir} from 'node:os'
import {BrowserRecords} from './records.mjs'

const secret = 'private-external-text'
const error = {key:'element_missing', message:secret}
const png = Buffer.from('89504e470d0a1a0a00', 'hex')
function fixture(t, enabled) {
  const base = realpathSync.native(mkdtempSync(join(tmpdir(), 'browser-records-')))
  const root = join(base, 'data')
  mkdirSync(root)
  t.after(() => rmSync(base, {recursive:true, force:true}))
  for (const [key, val] of Object.entries({PLUGIN_DATA:root, BROWSER_ERROR_SHOTS:enabled})) {
    const old = process.env[key]
    t.after(() => { if (old === undefined) delete process.env[key]; else process.env[key] = old })
    process.env[key] = val
  }
  const logs = []
  const records = new BrowserRecords(params => logs.push(params))
  records.start('browser_click')
  const page = Object.assign(new EventEmitter(), {
    url:() => 'https://example.org/' + secret, isClosed:() => false, mainFrame:() => page,
    locator:s => s, viewportSize:() => ({width:1280, height:720}), screenshot:async () => png
  })
  t.after(() => {
    records.close()
    assert.ok(!JSON.stringify(logs).includes(secret))
  })
  return {logs, page, records, base, root, dir:join(root, 'browser-errors')}
}

test('redacts reasons and names, never throttles tool failures or enables shots by default', async t => {
  const {records, logs, root, page} = fixture(t, 'true')
  let attempted = false
  page.screenshot = async () => { attempted = true }
  await records.failure(error, page)
  await records.failure({key:'busy'}, undefined, 'browser_open')
  await records.failure(error, page)
  records.finish()
  records.start('constructor')
  await records.failure({key:'__proto__', message:secret}, page)
  records.start(secret)
  await records.failure({key:secret}, page)
  assert.equal(logs.length, 5)
  assert.match(logs[0].data.message, /点击网页元素.*等待目标元素超时/)
  assert.match(logs[1].data.message, /打开网页.*另一项操作/)
  assert.equal(logs[0].data.message, logs[2].data.message)
  assert.match(logs[3].data.message, /浏览器操作.*无法完成网页操作/)
  for (const log of logs) {
    assert.equal(log.level, 'error')
    assert.equal(log.logger, 'browser')
    assert.ok(Number.isInteger(log.data.elapsedMs))
  }
  assert.equal(attempted, false)
  assert.deepEqual(readdirSync(root), [])
})

test('only main document responses are recorded, and event bursts are bounded', async t => {
  const {records, page, logs} = fixture(t, '0')
  records.watch(page)
  records.watch(page)
  const response = (status, navigation = true, frame = page) => page.emit('response', {
    status:() => status, request:() => ({isNavigationRequest:() => navigation, frame:() => frame})
  })
  response(404, false)
  response(403, true, {})
  response(secret)
  response(200)
  response(304)
  assert.equal(logs.length, 0)
  response(302)
  response(503)
  assert.equal(logs[0].level, 'info')
  assert.match(logs[1].data.message, /HTTP 503/)
  for (let i = 0; i < 30; i++) {
    page.emit('popup', page)
    page.emit('pageerror', Error(secret))
    page.emit('crash')
  }
  assert.equal(logs.length, 5)
  let accepted = 0, dismissed = 0
  for (const type of ['beforeunload','confirm','prompt','alert']) {
    page.emit('dialog', {type:() => type, message:() => secret, accept:async () => accepted++, dismiss:async () => dismissed++})
  }
  await Promise.resolve()
  assert.equal(accepted, 1)
  assert.equal(dismissed, 3)
  assert.equal(logs.length, 7)
  page.emit('close')
  assert.deepEqual(page.eventNames(), [])
  records.watch(page)
  records.close()
  assert.deepEqual(page.eventNames(), [])
})

test('unexpected navigations and local input issues are recorded without page details', t => {
  const {records, page, logs} = fixture(t, '0')
  records.watch(page)
  page.emit('framenavigated', {})
  page.emit('framenavigated', page)
  records.interactionFailed()
  records.disconnected()
  assert.deepEqual(logs.map(item => item.level), ['info', 'error', 'warning'])
  assert.match(logs[0].data.message, /跳转/)
})

test('Moli masks inputs with a temporary screenshot stylesheet', async t => {
  const {records, page} = fixture(t, '1')
  records.watch(page, 'moli')
  let options
  page.screenshot = async opts => { options = opts; return png }
  await records.failure(error, page)
  assert.match(options.style, /input.*textarea.*iframe.*visibility:hidden!important/)
  assert.equal(options.mask, undefined)
})

test('explicit local shots mask controls, rotate files and leave unrelated files untouched', async t => {
  const {records, page, dir, logs} = fixture(t, '1')
  let options
  page.screenshot = async opts => { options = opts; return png }
  mkdirSync(dir)
  const other = join(dir, 'rmt-browser-other.png')
  writeFileSync(other, secret)
  for (let i = 0; i < 12; i++) await records.failure(error, page)
  assert.equal(options.fullPage, false)
  assert.equal(options.path, undefined)
  assert.match(options.mask[0], /input.*textarea.*select.*contenteditable.*iframe/)
  assert.equal(readdirSync(dir).length, 11)
  assert.equal(readFileSync(other, 'utf8'), secret)
  assert.equal(logs.filter(l => l.level === 'info').length, 12)
  assert.ok(!JSON.stringify(logs).includes(png.toString('base64')))
})

test('skip active writers and recover an abandoned empty screenshot lock', async t => {
  const {records, page, dir} = fixture(t, '1')
  const lock = join(dir, '.writing')
  mkdirSync(lock, {recursive:true})
  await records.failure(error, page)
  assert.deepEqual(readdirSync(dir), ['.writing'])
  utimesSync(lock, 1, 1)
  await records.failure(error, page)
  assert.equal(readdirSync(dir).length, 1)
  assert.match(readdirSync(dir)[0], /\.png$/)
})

test('missing roots and linked shot directories are rejected before capture', async t => {
  const {records, page, dir, base, root} = fixture(t, '1')
  let attempted = false
  page.screenshot = async () => { attempted = true; return png }
  const outside = join(base, 'outside')
  mkdirSync(outside)
  rmSync(root, {recursive:true})
  await records.failure(error, page)
  assert.equal(attempted, false)
  mkdirSync(root)
  try { symlinkSync(outside, dir, 'junction') }
  catch (error) {
    if (error.code === 'EPERM') return t.skip('Creating directory links is not permitted')
    throw error
  }
  await records.failure(error, page)
  rmSync(dir, {recursive:true})
  rmSync(root, {recursive:true})
  symlinkSync(outside, root, 'junction')
  await records.failure(error, page)
  assert.deepEqual(readdirSync(outside), [])
  assert.equal(attempted, false)
})

test('closed, navigating, oversized or unresponsive pages cannot persist a screenshot', async t => {
  const {records, page, logs, dir} = fixture(t, '1')
  await records.failure(error, {...page, isClosed:() => true})
  await records.failure(error, {...page, url:() => 'about:blank'})
  await records.failure(error, {...page, screenshot:async () => { throw Error(secret) }})
  await records.failure(error, {...page, screenshot:async () => Buffer.concat([png, Buffer.alloc(4194304)])})
  await records.failure(error, {...page, screenshot:() => new Promise(() => {})})
  page.screenshot = async () => { page.url = () => 'https://example.org/changed'; return png }
  await records.failure(error, page)
  assert.deepEqual(readdirSync(dir), [])
  assert.equal(logs.filter(l => l.level === 'error').length, 6)
  assert.equal(logs.filter(l => l.level === 'warning').length, 6)
})
