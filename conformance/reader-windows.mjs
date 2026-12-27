// Real chat and isolated reader plugin; both the model and article stay on loopback.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { cp, mkdtemp, rm } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { launch, root, setValue, until } from './windows.mjs'

const packages = path.resolve(process.env.RMT_OPTIONAL_ROOT || path.join(root, 'target', 'debug', 'optional-plugins'))
const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-reader-'))
const model = 'local-reader'
const intro = '报告摘要。'.repeat(680)
const article = '本次验收通过了 37 项。'
const answers = ['已核对原文，验收通过 37 项。', '上次的页面已失效。']
let app, origin, pageId, serverError
let visits = 0, round = 0

function reply({ messages, tools }) {
  const names = tools.map(t => t.function.name).sort()
  assert.equal(names.length, 2)
  const call = (id, raw, args) => {
    const name = names.find(n => n.endsWith('__' + raw))
    assert.ok(name, raw)
    return { content: null, tool_calls: [{ id, type: 'function', function: { name, arguments: JSON.stringify(args) } }] }
  }
  const result = id => {
    const last = messages.at(-1)
    assert.equal(last.role, 'tool')
    assert.equal(last.tool_call_id, id)
    return JSON.parse(last.content)
  }
  switch (++round) {
    case 1:
      return call('open', 'reader_open', { url: origin + '/article' })
    case 2: {
      const opened = result('open')
      assert.equal(opened.ok, true, JSON.stringify(opened))
      const page = opened.result
      assert.equal(page.title, '验收报告')
      assert.ok(page.text.startsWith('报告摘要') && !page.text.includes(article))
      assert.ok(page.next_offset > 0)
      assert.deepEqual(page.links, [{ id: 1, label: '附件', url: origin + '/more' }])
      pageId = page.page_id
      assert.ok(typeof pageId === 'string' && pageId.length)
      return call('search', 'reader_read', { page_id: pageId, query: '验收通过' })
    }
    case 3: {
      const read = result('search')
      assert.equal(read.ok, true, JSON.stringify(read))
      assert.equal(read.result.page_id, pageId)
      assert.equal(read.result.found, true)
      assert.ok(read.result.offset > 0)
      assert.ok(read.result.text.includes(article))
      return call('again', 'reader_read', { page_id: pageId, offset: 0 })
    }
    case 4: {
      const read = result('again')
      assert.equal(read.ok, true, JSON.stringify(read))
      assert.equal(read.result.page_id, pageId)
      assert.equal(read.result.offset, 0)
      assert.ok(read.result.text.startsWith('报告摘要') && !read.result.text.includes(article))
      return { content: answers[0] }
    }
    case 5:
      assert.ok(messages.every(m => !m.tool_calls && m.role !== 'tool'))
      assert.ok(!JSON.stringify(messages).includes(article))
      return call('expired', 'reader_read', { page_id: pageId })
    case 6: {
      const expired = result('expired')
      assert.equal(expired.ok, false)
      assert.equal(expired.code, 'execution_error')
      assert.ok(!('result' in expired))
      return { content: answers[1] }
    }
    default: assert.fail('unexpected model request')
  }
}

const server = createServer(async (req, res) => {
  try {
    if (req.method === 'GET') {
      visits++
      assert.equal(req.url, '/article')
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' })
      return res.end('<!doctype html><title>验收报告</title><main><p>' + intro + '</p><p>' + article + '</p><a href="/more">附件</a></main>')
    }
    assert.equal(req.method, 'POST')
    assert.equal(req.url, '/v1/chat/completions')
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    const body = JSON.parse(Buffer.concat(chunks).toString())
    assert.equal(body.model, model)
    const message = { role: 'assistant', ...reply(body) }
    res.writeHead(200, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify({ id: 'chatcmpl-reader', object: 'chat.completion', model,
      choices: [{ index: 0, message, finish_reason: message.tool_calls ? 'tool_calls' : 'stop' }] }))
  } catch (error) {
    serverError ??= error
    res.writeHead(400).end()
  }
})

const role = name => '[data-role="' + name + '"]'
const el = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'
const tool = name => 'input[data-tool$="__reader_' + name + '"]'
const fill = (name, value) => setValue(app.main, role(name), value)
async function wait(expr) {
  await until(expr, () => serverError || app.main.eval(expr), 30000)
  if (serverError) throw serverError
}
async function click(selector) {
  const target = el(selector)
  await wait(target + '?.getClientRects().length && !' + target + '.disabled')
  await app.main.eval(target + '.click(); true')
}
async function ask(question, turn) {
  await fill('composer', question)
  await click(role('send'))
  if (!turn) {
    await wait('!!' + el(role('allow-once')))
    assert.ok(await app.main.eval(el('.permission .tool-preview') + '.textContent.includes(' + JSON.stringify(origin + '/article') + ')'))
    assert.equal(visits, 0, 'reader accessed article before approval')
    await click(role('allow-once'))
  }
  await wait(`[...document.querySelectorAll('[data-author="assistant"]')].at(-1)?.textContent.includes(${JSON.stringify(answers[turn])}) && !${el(role('stop'))}?.getClientRects().length`)
  assert.equal(visits, 1)
}

try {
  await cp(path.join(packages, 'rmt-reader'), path.join(home, 'plugins', 'rmt-reader'), { recursive: true })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  origin = 'http://127.0.0.1:' + server.address().port
  const probe = createServer()
  probe.listen(0, '127.0.0.1')
  await once(probe, 'listening')
  const { port } = probe.address()
  await new Promise(resolve => probe.close(resolve))
  app = await launch({ home, port })
  await click(role('settings'))
  await wait(el(role('base')) + '?.getClientRects().length')
  await fill('base', origin + '/v1')
  await fill('model', model)
  await click(role('save-settings'))
  await wait('!' + el(role('save-settings')) + '?.getClientRects().length')
  await click(role('tool-manage'))
  await app.main.eval(el('details' + role('plugins')) + '.open = true')
  const enable = role('plugin-enable') + '[data-plugin="rmt-reader"]'
  await wait('!!' + el(enable))
  assert.equal(await app.main.eval(el(enable) + '.textContent'), '信任并启用')
  for (const name of ['open', 'read']) assert.equal(await app.main.eval('!!' + el(tool(name))), false)
  await click(enable)
  await wait('!!' + el(tool('read')) + ' && !' + el(role('tool-refresh')) + '.disabled')
  for (const name of ['open', 'read']) {
    assert.equal(await app.main.eval(el(tool(name)) + '.checked'), false)
    await click(tool(name))
  }
  await app.main.eval('document.querySelector("#tool-menu").hidePopover(); true')
  await ask('打开 ' + origin + '/article 并查找验收通过的原文，再从头核对。', 0)
  console.log('PASS opt-in reader, one approved request, search and reread from the same page')
  await ask('还能读取上一轮的页面吗？', 1)
  assert.equal(round, 6)
  if (serverError) throw serverError
  console.log('PASS previous page unavailable to a new question in the same chat')
} finally {
  server.close()
  server.closeAllConnections()
  try { await app?.close() } finally {
    await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 })
  }
}
