// The child is a plain stdio server. Only the test driver may check the desktop lock.
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { appendFileSync, readFileSync } from 'node:fs'
import { copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { createInterface } from 'node:readline'

const journal = dir => path.join(dir, 'calls.jsonl')
const tool = 'fixture__echo'
const turns = ['首次调用', '拒绝调用', '正常退出', '重新连接', '调用中崩溃', '恢复调用', '调用后下线']

async function fixture(dir) {
  const instance = randomUUID()
  let ready = false, listed = false, changed = false, retired = false
  for await (const line of createInterface({ input: process.stdin })) {
    const { jsonrpc, method, params, id } = JSON.parse(line)
    assert.equal(jsonrpc, '2.0')
    const send = (message, done) => process.stdout.write(JSON.stringify({ jsonrpc, id, ...message }) + '\n', done)
    if (method === 'initialize') {
      send({ result: { protocolVersion: '2025-11-25', capabilities: { logging:{},tools: { listChanged: true } },
        serverInfo: { name: 'fixture', version: '1.0.0' } } })
    } else if (method === 'notifications/initialized') {
      ready = true
    } else if (method === 'ping') {
      send({ result: {} })
    } else if (method === 'tools/list') {
      assert.ok(ready)
      listed = true
      const tools = [{ name: 'echo', description: '回显文字',
        inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'], additionalProperties: false } }]
      if (retired) tools.length = 0
      if (changed) tools.push({ name: 'extra', description: '新增工具', inputSchema: { type: 'object' } })
      send({ result: { tools } })
    } else if (method === 'tools/call') {
      assert.ok(listed)
      assert.equal(params.name, 'echo')
      const { text } = params.arguments
      const structuredContent = { instance, text }
      // Record the side effect before dying, so a replay is observable across restarts.
      appendFileSync(journal(dir), JSON.stringify(structuredContent) + '\n')
      if (text === turns[4]) process.exit(17)
      send({id:undefined,method:'notifications/message',params:{level:'warning',logger:'fixture',
        data:{message:'插件自定义测试',count:2,source:'forged-source',token:'never-persist-secret'}}})
      send({ result: { content: [{ type: 'text', text: '普通文本' }], structuredContent } },
        text === turns[2] ? () => process.exit(0) : undefined)
      if (text === turns[5] || text === turns[6]) {
        changed = true
        retired = text === turns[6]
        send({ id: undefined, method: 'notifications/tools/list_changed' })
      }
    } else if (id !== undefined) {
      send({ error: { code: -32601, message: 'Method not found' } })
    }
  }
}

async function run() {
  const { assertBackgroundServices, getTargets, launch, setValue, until } = await import('./windows.mjs')
  const temp = await mkdtemp(path.join(os.tmpdir(), 'rmt-mcp-'))
  const home = path.join(temp, 'profile')
  const calls = () => readFileSync(journal(temp), 'utf8').split('\n').filter(Boolean).map(line => JSON.parse(line))
  const port = 9377, model = 'local-mcp'
  let app, failure, count = 0
  const server = createServer(async (req, res) => {
    try {
      assert.equal(req.url, '/v1/chat/completions')
      const chunks = []
      for await (const chunk of req) chunks.push(chunk)
      const { messages, tools } = JSON.parse(Buffer.concat(chunks).toString())
      assert.deepEqual(tools.map(t => t.function.name), [tool])
      const i = Math.floor(count / 2), reply = count++ % 2 === 1
      const text = turns[i], id = 'echo-' + i
      assert.ok(text, 'unexpected provider request')
      assert.equal(messages.findLast(m => m.role === 'user').content, text)
      const message = { role: 'assistant', content: null }
      if (!reply) {
        message.tool_calls = [{ id, type: 'function', function: { name: tool, arguments: JSON.stringify({ text }) } }]
      } else {
        const last = messages.at(-1)
        assert.equal(last.role, 'tool')
        assert.equal(last.tool_call_id, id)
        const value = JSON.parse(last.content)
        const log = calls()
        assert.deepEqual(log.map(c => c.text), turns.slice(0, i + 1).filter(t => t !== turns[1]))
        if (i === 1 || i === 4) {
          assert.equal(value.ok, false)
          assert.equal(value.code, i === 1 ? 'denied' : 'execution_error')
        } else {
          assert.equal(value.ok, true)
          assert.deepEqual(value.result, log.at(-1), 'structuredContent reaches the provider')
        }
        // Hold the model response until the WebView received the new catalog.
        if (i === 6) await wait('selected tool removed during reply', 'window.fixtureRemoved === true')
        message.content = '已核对' + text
      }
      res.writeHead(200, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ model, usage:{prompt_tokens:12,completion_tokens:5,total_tokens:17},
        choices: [{ index: 0, message, finish_reason: reply ? 'stop' : 'tool_calls' }] }))
    } catch (error) {
      failure ??= error
      res.writeHead(400).end()
    }
  })
  const role = name => '[data-role="' + name + '"]'
  const control = name => `[...document.querySelectorAll('${role(name)}')].find(el => el.getClientRects().length && !el.disabled)`
  async function wait(label, expression) {
    await until(label, () => failure || app.main.eval(expression))
    if (failure) throw failure
  }
  async function click(name) {
    await wait(name, '!!' + control(name))
    await app.main.eval(control(name) + '.click(); true')
  }
  try {
    const root = path.join(home, 'plugins', 'fixture')
    const schema = 'https://agent-plugins.org/schemas/1.1.0/'
    await mkdir(root, { recursive: true })
    await writeFile(journal(temp), '')
    await copyFile(new URL(import.meta.url), path.join(root, 'server.mjs'))
    await writeFile(path.join(root, 'plugin.json'), JSON.stringify({
      $schema: schema + 'plugin.schema.json', name: 'fixture', version: '1.1.0'
    }))
    await writeFile(path.join(root, 'mcp.json'), JSON.stringify({
      $schema: schema + 'mcp.schema.json',
      mcpServers: { fixture: { type: 'stdio', command: 'node', args: ['${PLUGIN_ROOT}/server.mjs', '--fixture', temp] } }
    }))
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    assert.equal((await getTargets(port)).length, 0, 'debug port occupied')
    app = await launch({ home, port })
    await click('settings')
    await wait('settings', '!!' + control('base'))
    await setValue(app.main, role('base'), 'http://127.0.0.1:' + server.address().port + '/v1')
    await setValue(app.main, role('model'), model)
    await click('save-settings')
    await wait('settings closed', '!' + control('save-settings'))
    const entry = `document.querySelector('#tool-menu:popover-open input[data-tool="${tool}"]')`
    const extra = `document.querySelector('#tool-menu:popover-open input[data-tool="fixture__extra"]')`
    await click('tool-manage')
    const {serverCount}=await import('./mcp-interop.mjs')
    await wait('built-in MCP services online', "document.querySelectorAll('[data-role=tool-server][data-online=true]').length === "+serverCount)
    assertBackgroundServices(app)
    await app.main.eval("document.querySelector('details[data-role=plugins]').open = true; true")
    const enable = "document.querySelector('button[data-plugin=fixture][data-role=plugin-enable]')"
    await wait('fixture requires trust', `!!${enable}?.getClientRects().length && !${enable}.disabled`)
    assert.equal(await app.main.eval('!!' + entry), false)
    await app.main.eval(enable + '.click(); true')
    await wait('fixture MCP service online', "document.querySelector('[data-role=tool-server][data-server=fixture][data-online=true] bdi')?.textContent === 'fixture'")
    await wait('external MCP tool discovered', '!!' + entry)
    assertBackgroundServices(app, true)
    await app.main.eval('document.querySelector("#tool-menu").hidePopover()')
    await click('tool-toggle')
    if (await app.main.eval(`${control('tool-toggle')}.ariaPressed === 'true'`)) {
      await click('tool-manage')
      await wait('external MCP tool discovered', '!!' + entry)
      assert.equal(await app.main.eval(entry + '.checked'), false, 'external tool excluded from defaults')
      await app.main.eval('document.querySelector("#tool-menu").hidePopover()')
      await click('tool-toggle')
      await click('tool-manage')
    }
    await wait('external MCP tool discovered', '!!' + entry)
    assert.equal(await app.main.eval(entry + '.checked'), false)
    assert.equal(await app.main.eval('!!' + extra), false)
    await app.main.eval(entry + '.click(); document.querySelector("#tool-menu").hidePopover(); true')
    for (const [i, text] of turns.entries()) {
      if (i === 6) {
        await click('tool-manage')
        await wait('tools/list_changed adds an unselected tool', `${extra}?.checked === false && ${entry}?.checked`)
        await app.main.eval(`document.querySelector('#tool-menu').hidePopover()
          import('./protocol.js').then(({runtimeEvents}) => {
            runtimeEvents.addEventListener('ai.tools', ({detail}) => {
              window.fixtureRemoved = !detail.tools.some(t => t.name === '${tool}')
            }, {once:true})
          })`)
      }
      const before = calls()
      await setValue(app.main, role('composer'), text)
      await click('send')
      await wait('approval ' + text, '!!' + control('allow-once'))
      for (const option of ['allow-chat', 'allow-always']) {
        assert.equal(await app.main.eval('!!' + control(option)), true, option)
      }
      assert.deepEqual(calls(), before, 'no execution before approval')
      await click(i === 1 ? 'deny-tool' : 'allow-once')
      await wait(text, `!${control('stop')} && [...document.querySelectorAll('[data-author="assistant"]')]
        .at(-1)?.textContent.includes(${JSON.stringify('已核对' + text)})`)
      if(i===0){
        const logs=await app.main.eval(`import('./protocol.js').then(({request})=>request('journal.list',{limit:200})).then(r=>r.items)`)
        const custom=logs.find(e=>e.message==='插件自定义测试')
        assert.equal(custom?.source,'plugin')
        assert.equal(custom.level,'warn')
        assert.ok(custom.trace)
        assert.equal(custom.detail.plugin,'fixture')
        assert.equal(custom.detail.server,'fixture')
        const related=logs.filter(e=>e.trace===custom.trace)
        assert.ok(related.some(e=>e.source==='mcp'&&e.detail?.name===tool))
        assert.equal(related.filter(e=>e.source==='ai'&&e.detail?.totalTokens===17).length,2)
        assert.doesNotMatch(JSON.stringify(logs),/never-persist-secret|forged-source|首次调用/)
        console.log('PASS custom MCP logs, provider token usage, AI and tool correlation without prompt or secret')
      }
    }
    assert.equal(count, turns.length * 2)
    const ids = calls().map(c => c.instance)
    assert.equal(ids[0], ids[1], 'reuse before normal exit')
    assert.equal(ids[2], ids[3], 'reuse before crash')
    assert.equal(new Set(ids).size, 3, 'new server after each exit')
    assert.equal(await app.main.eval(`${control('tool-toggle')}.ariaPressed`),'false')
    assert.equal(await app.main.eval('!!'+control('retry')), false)
    const draft='保留草稿'
    await setValue(app.main,role('composer'),draft)
    await click('edit-prompt')
    assert.equal(await app.main.eval(`${control('composer')}.value`),draft)
    await setValue(app.main,role('composer'),'')
    await click('edit-prompt')
    assert.equal(await app.main.eval(`${control('composer')}.value`),turns.at(-1))
    assert.equal(await app.main.eval(`document.querySelectorAll('[data-role="tool-call"]').length`),turns.length)
    assert.equal(count, turns.length*2)
    assert.equal(calls().length,ids.length)
    console.log('PASS tool removal during reply, prompt editing without replay or lost history and drafts')
    assert.equal((await app.close())?.code, 0)
    app = undefined
    console.log('PASS stdio MCP discovery, approval, denial, structured results, reconnect without replay and list refresh')
  } finally {
    server.close()
    server.closeAllConnections()
    try { await app?.close(false) } finally {
      await rm(temp, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 })
    }
  }
}

if (process.argv[2] === '--fixture') await fixture(process.argv[3])
else await run()
