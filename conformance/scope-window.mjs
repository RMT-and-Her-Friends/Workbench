import { once } from 'node:events'
import { mkdtemp, rm } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { launch, setValue, reviewShot } from './windows.mjs'

const model = '同名测试模型'
const role = name => '[data-role=' + name + ']'
const element = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'
const visible = expr => expr + '?.getClientRects().length'
const turns = body => body.messages.filter(m => m.role !== 'system').map(m => [m.role, m.content])
const reply = content => ({ role: 'assistant', content })

async function isolated(test) {
  const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-scope-'))
  const servers = []
  let app
  async function service(answer) {
    const requests = []
    const server = createServer(async (req, res) => {
      res.setHeader('Content-Type', 'application/json')
      if (req.method === 'GET') return res.end(JSON.stringify({ data: [{ id: model }] }))
      const chunks = []
      for await (const chunk of req) chunks.push(chunk)
      const body = JSON.parse(Buffer.concat(chunks))
      const message = answer(requests.push(body))
      res.end(JSON.stringify({
        id: 'test', object: 'chat.completion', model,
        choices: [{ index: 0, message, finish_reason: message.tool_calls ? 'tool_calls' : 'stop' }],
      }))
    })
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    servers.push(server)
    return { url: 'http://127.0.0.1:' + server.address().port + '/v1', requests }
  }
  async function close() {
    if (app) {
      await app.close()
      app = null
    }
  }
  async function start() {
    await close()
    app = await launch({ home, port: 9498 })
    await app.main.wait(element(role('home-macro-new')) + '?.disabled === false')
  }
  const wait = expr => app.main.wait(expr)
  const ui = expr => app.main.eval(expr)
  async function click(name) {
    const btn = element(name.includes('[') ? name : role(name))
    await wait(visible(btn) + ' && !' + btn + '.disabled')
    await ui(btn + '.click(); true')
  }
  const fill = (name, value) => setValue(app.main, role(name), value)
  async function configure(server, name = model, key) {
    await click('settings')
    await fill('base', server.url)
    await fill('model', name)
    if (key !== undefined) await fill('key', key)
    await click('save-settings')
    await wait('!document.querySelector("#settings[open]")')
  }
  async function send(question) {
    await fill('composer', question)
    await click('send')
  }
  const received = text => wait(element('.messages') + '.innerText.includes(' + JSON.stringify(text) + ')')
  try {
    const shot = name => reviewShot(app, name)
    await test({ home, service, start, close, wait, ui, click, configure, send, received, fill, shot })
  } finally {
    try {
      await app?.close()
    } finally {
      for (const server of servers) {
        server.close()
        server.closeAllConnections()
      }
      await rm(home, { recursive: true, force: true, maxRetries: 6, retryDelay: 200 })
    }
  }
}

export { isolated, model, role, element, visible, turns, reply }
