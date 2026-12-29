import {trustFixtureMacro} from './windows.mjs'
// Local model fixture only. Pass --preview to open a test page on this same server.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { launch, promptMacroTools, reviewFixtureTools, root, setValue, until } from './windows.mjs'

const packages = path.resolve(process.env.RMT_OPTIONAL_ROOT || path.join(root, 'target', 'debug', 'plugins'))
const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-browser-errors-'))
const plugin = 'rmt-browser', rawName = 'browser_switch', args = { tab_id: 'expired' }
const model = 'local-browser', answer = '切换失败。'
let app, serverError, hint
let round = 0
const preview = process.argv.includes('--preview')
const engine = process.env.BROWSER_ENGINE || 'auto', mode = process.env.BROWSER_MODE || 'headless'

const server = createServer(async (req, res) => {
  try {
    if (preview && req.method === 'GET' && req.url === '/preview') {
      res.writeHead(200, {'content-type':'text/html'})
      return res.end('<title>Test page</title><h1>Private example</h1>')
    }
    assert.equal(req.method, 'POST')
    assert.equal(req.url, '/v1/chat/completions')
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    const body = JSON.parse(Buffer.concat(chunks).toString())
    assert.equal(body.model, model)
    assert.equal(body.tools.length, preview ? 2 : 1)
    assert.doesNotMatch(JSON.stringify(body), /sessionPreview|rmt:\/\/session|iVBORw0KGgo|Private example/)
    const toolName = suffix => body.tools.find(t => t.function.name.endsWith('__' + suffix)).function.name
    const name = toolName(rawName)
    const message = { role: 'assistant', content: null }
    round++
    if (preview && round === 1) {
      const url = 'http://127.0.0.1:' + server.address().port + '/preview'
      message.tool_calls = [{ id:'open', type:'function', function:{
        name:toolName('browser_open'), arguments:JSON.stringify({url, engine, mode})
      }}]
    } else if (round === (preview ? 2 : 1)) {
      message.tool_calls = [{ id: 'switch', type: 'function', function: { name, arguments: JSON.stringify(args) } }]
    } else {
      assert.equal(round, preview ? 3 : 2)
      const last = body.messages.at(-1)
      assert.equal(last.role, 'tool')
      assert.equal(last.tool_call_id, 'switch')
      assert.deepEqual(JSON.parse(last.content), {
        ok: false, code: 'execution_error', error: '外部服务报告工具执行失败。', effect: 'unknown'
      })
      assert.ok(!JSON.stringify(body.messages).includes(hint))
      message.content = answer
    }
    res.writeHead(200, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify({ id: 'chatcmpl-browser', object: 'chat.completion', model,
      choices: [{ index: 0, message, finish_reason: message.tool_calls ? 'tool_calls' : 'stop' }] }))
  } catch (error) {
    serverError ??= error
    res.writeHead(400).end()
  }
})

const role = name => '[data-role="' + name + '"]'
const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'
const ui = expr => app.main.eval(expr)
async function wait(expr) {
  await until(expr, () => serverError || ui(expr), 30000)
  if (serverError) throw serverError
}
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
  await mkdir(path.join(home, 'macros'))
  const steps = [{ kind: 'tool', id: 'switch', plugin, server: plugin + '/browser', rawName, args }]
  await writeFile(path.join(home, 'macros', 'library.json'), JSON.stringify({ version: 1,
    items: [{ id: 'macro-check', name: '切换失效标签页', kind: 'macro', parent: null, steps }] }))
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const probe = createServer()
  probe.listen(0, '127.0.0.1')
  await once(probe, 'listening')
  const { port } = probe.address()
  await new Promise(resolve => probe.close(resolve))
  app = await launch({ home, port })
  await click(role('settings'))
  await wait(el(role('base')) + '?.getClientRects().length')
  await setValue(app.main, role('base'), 'http://127.0.0.1:' + server.address().port + '/v1')
  await setValue(app.main, role('model'), model)
  await click(role('save-settings'))
  await wait('!' + el(role('save-settings')) + '?.getClientRects().length')
  await click(role('tool-manage'))
  await ui(el('details' + role('plugins')) + '.open = true')
  await click(role('plugin-enable') + '[data-plugin="rmt-browser"]')
  const tool = 'input[data-tool$="__browser_switch"]'
  await wait('!!' + el(tool) + ' && !' + el(role('tool-refresh')) + '.disabled')
  assert.equal(await ui(el(tool) + '.checked'), false)
  await click(tool)
  if (preview) await click('input[data-tool$="__browser_open"]')
  await ui('document.querySelector("#tool-menu").hidePopover(); true')
  await setValue(app.main, role('composer'), '切换到标签页 expired')
  await click(role('send'))
  await wait(`!!document.querySelector('[data-role=allow-once]') || !!document.querySelector('.toast')?.textContent.includes('重新核对后发送')`)
  assert.ok(round>0, 'No model request after send: '+await ui("document.querySelector('.toast')?.textContent"))
  await click(role('allow-once'))
  if (preview) {
    await wait('!!document.querySelector(".tool-step[data-state=success]")')
    await click('.tool-trace .session-view')
    await wait('document.querySelector(".session-picture img")?.naturalWidth===1280')
    await click('.session-picture button:first-of-type')
    await wait('!document.querySelector(".session-picture img").hidden')
    await click('.session-picture button:last-child')
    await wait('!document.querySelector(".session-picture")')
    await click(role('allow-once'))
    console.log('PASS live chat preview and refresh while awaiting approval, ' + engine + ' ' + mode)
  }
  await wait(`[...document.querySelectorAll('[data-author="assistant"]')].at(-1)?.textContent.includes(${JSON.stringify(answer)}) && !${el(role('stop'))}?.getClientRects().length`)
  assert.equal(round, preview ? 3 : 2)
  assert.equal(await ui('!!document.querySelector(".tool-trace .session-view")'), false)
  const failed = '.tool-step[data-state=error]'
  if (await ui('!!' + el(failed + ' details:not([open])'))) await click(failed + ' summary')
  await checkHint(failed)
  console.log('PASS browser hint visible in chat, generic error only for the model')

  await click('[data-macro-id="macro-check"]')
  await promptMacroTools(app.main,'rmt-browser')
  await reviewFixtureTools(app.main, steps)
  await trustFixtureMacro(ui,'macro-check')
  await click(role('macro-run'))
  await click(role('macro-once'))
  await checkHint('.mr-fault')
  await click(role('repair-fail'))
  await wait('!' + el('.mr-fault'))
  const logs = await ui(`import('./protocol.js').then(async ({request}) => {
    const result = await request('journal.list',{source:'plugin',limit:100})
    return result.items.filter(item => item.detail.logger==='browser' && item.level==='error')
  })`)
  assert.equal(logs.length, 2, JSON.stringify(logs))
  for (const entry of logs) {
    assert.ok(entry.time > 0 && entry.detail.data.elapsedMs >= 0)
    assert.ok(entry.message.includes(hint))
    assert.doesNotMatch(JSON.stringify(entry), /expired|iVBORw0KGgo/)
  }
  console.log('PASS same browser hint visible in macro repair, both errors recorded in journal')
} finally {
  server.close()
  server.closeAllConnections()
  try { await app?.close() } finally {
    await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 })
  }
}
