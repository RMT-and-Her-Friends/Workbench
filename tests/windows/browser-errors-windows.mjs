import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
// 只在临时用户资料中触发一次失效标签错误，核对宏修复提示和插件日志。
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { launch, promptMacroTools, reviewFixtureTools, root, trustFixtureMacro } from '../helpers/windows.mjs'
import { workspaceManagement } from '../helpers/workspace-management.mjs'

const packages = path.resolve(process.env.RMT_OPTIONAL_ROOT || path.join(root, 'target', 'debug', 'plugins'))
const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-browser-errors-'))
const plugin = 'rmt-browser', rawName = 'browser_switch', args = { tab_id: 'expired' }
let app, page, hint

const role = name => '[data-role="' + name + '"]'
const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'
const ui = expr => page.eval(expr)
const wait = expr => page.wait(expr, {timeout:30000})
async function click(selector) {
  const target = el(selector)
  await wait(target + '?.getClientRects().length && !' + target + '.disabled && !' + target + '.closest("[inert]")')
  await ui(target + '.click(); true')
}
async function checkHint(selector) {
  await wait(el(selector) + '?.getClientRects().length')
  const text = await ui(el(selector) + '.innerText')
  assert.ok(text.includes(hint), text)
}

try {
  const dest = path.join(home, 'plugins', plugin)
  await cp(path.join(packages, plugin), dest, { recursive: true })
  const manifest = JSON.parse(await readFile(path.join(dest, 'plugin.json'), 'utf8'))
  hint = manifest.extensions['local.rmt.workbench'].errorHints.tab_missing
  assert.ok(hint?.length)
  await mkdir(createMacroStore(home))
  const steps = [{ kind: 'tool', id: 'switch', plugin, server: plugin + '/browser', rawName, args }]
  await writeFile(macroFile(home,'library.json'), JSON.stringify({ version: 1,
    items: [{ id: 'macro-check', name: '切换失效标签页', kind: 'macro', parent: null, steps }] }))
  const probe = createServer()
  probe.listen(0, '127.0.0.1')
  await once(probe, 'listening')
  const { port } = probe.address()
  await new Promise(resolve => probe.close(resolve))
  app = await launch({ home, port })
  await workspaceManagement(app).toggle(plugin, true)
  page = await app.main.workspace('rmt-macro')
  await click('[data-macro-id="macro-check"]')
  await promptMacroTools(app.main,'rmt-browser')
  await reviewFixtureTools(page, steps)
  await trustFixtureMacro(ui,'macro-check')
  await click(role('macro-run'))
  await click(role('macro-once'))
  await checkHint('.mr-fault')
  await click(role('repair-fail'))
  await wait('!' + el('.mr-fault'))
  const logs = await app.main.eval(`import('./protocol.js').then(async ({request}) => {
    const result = await request('journal.list',{source:'plugin',limit:100})
    return result.items.filter(item => item.detail.logger==='browser' && item.level==='error')
  })`)
  assert.equal(logs.length, 1, JSON.stringify(logs))
  for (const entry of logs) {
    assert.ok(entry.time > 0 && entry.detail.data.elapsedMs >= 0)
    assert.ok(entry.message.includes(hint))
    assert.doesNotMatch(JSON.stringify(entry), /expired|iVBORw0KGgo/)
  }
  console.log('通过：宏修复提示与浏览器插件错误日志一致，单次调用只记录一次错误')
} finally {
  try { await app?.close() } finally {
    await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 })
  }
}
