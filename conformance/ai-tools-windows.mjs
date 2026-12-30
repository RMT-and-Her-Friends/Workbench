// Real single-window tool loop with a local OpenAI-compatible provider.
// The only file made available to the provider is test data created here.
import {aiFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { getTargets, launch, root, setValue, sleep, until } from './windows.mjs'

const temp = await mkdtemp(path.join(os.tmpdir(), 'rmt-ai-tools-'))
const home = path.join(temp, 'profile')
const directory = path.join(temp, '项目资料')
const file = path.join(directory, '进度记录.txt')
const literal = '<span data-test-markup>原样文本</span>'
const content = '已完成 20 项。\n' + literal + '\n' + randomUUID()
const screenshots = process.env.RMT_ARCHITECTURE_DESKTOP
  ? path.join(temp, 'screenshots') : path.join(root, 'dist', 'screenshots')
const model = 'local-tools'
const questions = [
  '核对项目进度，计算 (2 + 3) × 4，读取进度记录并列出同目录的文件。',
  '请再次读取这份记录。',
  '检查工具名称和参数。',
  '再检查一次目录。',
  '只用文字回答。',
  '授权后连续两次读取记录。',
  '重新打开工具后读取记录。',
  '重新启动后读取记录。',
  '只查询本机时间。',
  '读取后等待下一轮模型响应。',
  '在另一对话中等待读取确认。',
  '更新密钥后再次读取记录。',
]
const answers = [
  '计算结果为 **20**，与进度记录一致。\n\n项目资料中有一份文件：`进度记录.txt`。',
  null,
  '工具名称和参数均需检查。' + literal,
  null,
  '本次仅进行文字对话。',
  '两次读取结果一致。',
  '已重新授权。',
  null,
  '已获取本机时间，文件工具未开启。',
]

const call = (id, name, args) => ({ id, type: 'function', function: { name, arguments: JSON.stringify(args) } })
const pair = [call('c1', 'calculate', { expression: '(2+3)*4' }), call('c2', 'read_file', { path: file })]
const list = [call('c3', 'list_directory', { path: directory })]
const denied = [call('c4', 'read_file', { path: file })]
const invalid = [call('c5', 'missing_tool', {}), call('c6', 'read_file', {})]
const stopped = [call('c7', 'list_directory', { path: directory })]

const readAgain = id => [call(id, 'read_file', { path: file })]
const grant = readAgain('c8'), reuse = readAgain('c9'), reset = readAgain('c10'), afterRestart = readAgain('c11')
const clock = [call('c12','get_current_time',{}), ...readAgain('c13')]
const beforeSave = readAgain('c14')

// Each row describes one provider request, including follow-ups within the same reply.
// [user turn, expected tool results, response or next calls]
const rounds = [
  [0, null, pair], [0, pair, list], [0, list, answers[0]],
  [1, null, denied],
  [2, null, invalid], [2, invalid, answers[2]],
  [3, null, stopped], // no continuation is allowed after Stop
  [4, null, answers[4]],
  [5, null, grant], [5, grant, reuse], [5, reuse, answers[5]],
  [6, null, reset], [6, reset, answers[6]],
  [7, null, afterRestart],
  [8, null, clock], [8, clock, answers[8]],
  [9, null, beforeSave], [9, beforeSave, null],
  [10, null, readAgain('c15')], [11, null, readAgain('c16')],
]

function interleaved(res) {
  res.writeHead(200, { 'Content-Type': 'text/event-stream; charset=utf-8' })
  const chunk = (delta, finish_reason = null) => res.write('data: ' + JSON.stringify({
    id: 'chatcmpl-local', object: 'chat.completion.chunk', model, choices: [{ index: 0, delta, finish_reason }],
  }) + '\r\n\r\n')
  const add = (index, args, first = false) => {
    const { id, type, function: fn } = pair[index]
    const part = first ? { index, id, type, function: { name: fn.name, arguments: args } }
      : { index, function: { arguments: args } }
    chunk({ tool_calls: [part] })
  }
  const [expression, filename] = pair.map(c => c.function.arguments)
  const split = filename.indexOf('进度记录') + 1
  chunk({ role: 'assistant' })
  add(0, expression.slice(0, 8), true)
  add(1, filename.slice(0, split), true)
  add(0, expression.slice(8))
  add(1, filename.slice(split))
  chunk({}, 'tool_calls')
  res.end('data: [DONE]\r\n\r\n')
}

function respond(res, value) {
  const calls = Array.isArray(value)
  const message = { role: 'assistant', ...(calls ? { content: null, tool_calls: value } : { content: value }) }
  res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' })
  res.end(JSON.stringify({ id: 'chatcmpl-local', object: 'chat.completion', model,
    choices: [{ index: 0, message, finish_reason: calls ? 'tool_calls' : 'stop' }] }))
}

// Verify the wire protocol, including correlation IDs, independent of the UI summaries.
function results(messages, calls) {
  const [assistant, ...replies] = messages.slice(-1 - calls.length)
  assert.equal(assistant.role, 'assistant')
  assert.deepEqual(assistant.tool_calls.map(c => [c.id, c.function.name, JSON.parse(c.function.arguments)]),
    calls.map(c => [c.id, c.function.name, JSON.parse(c.function.arguments)]))
  return replies.map((reply, i) => {
    assert.equal(reply.role, 'tool')
    assert.equal(reply.tool_call_id, calls[i].id)
    return JSON.parse(reply.content)
  })
}
function failure(value, code) {
  assert.equal(value.ok, false)
  assert.equal(value.code, code)
  assert.match(value.error, /[\u4e00-\u9fff]/)
  assert.ok(!('result' in value))
}

let count = 0
let serverError
let waiting = false, disconnected = false
const server = createServer(async (req, res) => {
  try {
    assert.equal(req.method, 'POST')
    assert.equal(req.url, '/v1/chat/completions')
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    const body = JSON.parse(Buffer.concat(chunks).toString())
    assert.equal(body.model, model)
    const { messages, tools } = body
    const next = rounds[count++]
    assert.ok(next, 'unexpected additional provider request')
    const [turn, previous, output] = next
    if (turn === 11) assert.equal(req.headers.authorization, 'Bearer local-test-key')
    assert.equal(messages.findLast(m => m.role === 'user')?.content, questions[turn], 'provider request ' + count)
    if (!previous) {
      assert.ok(messages.every(m => !m.tool_calls && m.role !== 'tool'), 'prior tool results are not replayed')
      assert.ok(!JSON.stringify(messages).includes(content.split('\n').at(-1)), 'prior raw file payload cannot cross turns')
    }
    if (turn === 4) {
      assert.ok(!Object.hasOwn(body, 'tools'), 'plain chat must omit the tools field')
      return respond(res, output)
    }
    const names = tools.filter(t => t.type === 'function').map(t => t.function.name)
    if (turn === 8) {
      assert.deepEqual(names,['get_current_time'])
      assert.ok(!JSON.stringify(messages).includes(questions[0]))
    } else {
      assert.deepEqual(names.sort(),['calculate','list_directory','read_file'])
    }
    if (output === pair) {
      assert.equal(body.stream, true)
      return interleaved(res)
    }
    if (previous) {
      const [one, two] = results(messages, previous)
      if (previous === clock) {
        assert.match(one.result.local,/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/)
        failure(two,'unknown_tool')
      }
      else if (previous === invalid) {
        failure(one, 'unknown_tool')
        failure(two, 'invalid_arguments')
      } else if (previous === list) {
        assert.ok(one.ok)
        assert.deepEqual(one.result.entries, [{ name: path.basename(file), kind: 'file' }])
      } else {
        if (previous === pair) {
          assert.ok(one.ok)
          assert.equal(one.result.value, 20)
        }
        const read = previous === pair ? two : one
        assert.ok(read.ok)
        assert.equal(read.result.text, content)
      }
    }
    if (previous === beforeSave) {
      // Hold the follow-up open. The host must disconnect even without another model delta.
      res.on('close', () => { disconnected = true })
      waiting = true
      return
    }
    respond(res, output)
  } catch (error) {
    serverError ??= error
    if (!res.headersSent) res.writeHead(400)
    res.end()
  }
})

let app,chat
const role = id => '[data-role="' + id + '"]'
const control = id => `[...document.querySelectorAll('${role(id)}')].find(el => el.getClientRects().length && !el.disabled)`
const calls = `[...document.querySelectorAll('[data-role="tool-call"]')]`
const states = `${calls}.map(el => el.dataset.state)`
const toggle = `${control('tool-toggle')}?.getAttribute('aria-pressed')`
const fill = (id, text) => setValue(chat, role(id), text)
async function wait(label, expression) {
  await until(label, () => serverError || chat.eval(expression))
  if (serverError) throw serverError
}
async function click(id) {
  await wait(id + ' available', `!!${control(id)}`)
  await chat.eval(`${control(id)}.click(); true`)
}
async function start(port) {
  assert.equal((await getTargets(port)).length, 0, 'debug port is occupied')
  app = await launch({ home, port })
  chat = await app.main.workspace('rmt-chat')
  await wait('tool toggle ready', `!!${control('tool-toggle')}`)
}
async function close() {
  const result = await app.close()
  app = undefined
  assert.equal(result?.code, 0, 'desktop exited cleanly')
}
async function enableTools(enabled) {
  if (await chat.eval(toggle) !== String(enabled)) await click('tool-toggle')
  if (enabled && await chat.eval("!!document.querySelector('#tool-menu:popover-open')")) {
    for (const name of ['calculate','list_directory','read_file']) {
      await chat.eval(`document.querySelector('input[data-tool="${name}"]').click(); true`)
    }
    await click('tool-done')
  }
  await wait('tool mode ' + enabled, `${toggle} === '${enabled}'`)
}
async function submit(turn) {
  const before = count
  await fill('composer', questions[turn])
  await click('send')
  await until('model request for ' + questions[turn], () => serverError || count > before)
  if (serverError) throw serverError
}
async function approval() {
  await wait('inline approval', `!!${control('allow-once')}?.closest('[data-role="message"]') && !!${control('deny-tool')}`)
}
async function refuse() {
  const before = count
  await click('deny-tool')
  await wait('denial ends this turn', `${states}.at(-1) === 'denied' && !${control('stop')} && !${control('allow-once')}`)
  assert.equal(count, before, 'no model request after a denial')
  assert.equal(await readFile(file, 'utf8'), content)
}
async function complete(turn) {
  const text = JSON.stringify(answers[turn].replaceAll('**', '').split('\n')[0])
  await wait('model response ' + turn, `!${control('stop')} && [...document.querySelectorAll('[data-author="assistant"]')].at(-1)?.textContent.includes(${text})`)
}
async function shot(name) {
  await sleep(220)
  const { result } = await app.main.send('Page.captureScreenshot', { format: 'png' })
  assert.ok(result?.data)
  await writeFile(path.join(screenshots, name + '.png'), Buffer.from(result.data, 'base64'))
}

try {
  await mkdir(directory)
  await writeFile(file, content)
  await mkdir(screenshots, { recursive: true })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  await start(9374)
  assert.equal(await chat.eval(toggle), 'false')
  await click('settings')
  await wait('connection settings', `!!${control('base')}`)
  await fill('base', 'http://127.0.0.1:' + server.address().port + '/v1')
  await fill('model', model)
  await click('save-settings')
  await wait('settings closed', `!${control('save-settings')}`)
  await enableTools(true)

  await submit(0)
  await approval()
  assert.equal(count, 1, 'no continuation before file approval')
  await shot('ai-approval')
  await click('allow-once')
  await until('follow-up directory request', () => serverError || count === 2)
  await approval()
  await click('allow-once')
  await complete(0)
  assert.deepEqual(await chat.eval(states), ['success', 'success', 'success'])
  assert.ok(await chat.eval(`${calls}.every(el => {
    const detail = el.closest('details') || el.querySelector('details')
    const heading = detail?.querySelector('summary')
    if (!heading?.textContent.trim()) return false
    const expanded = detail.open
    if (!expanded) heading.click()
    const hasDetail = detail.open && detail.textContent.trim().length > heading.textContent.trim().length
    if (!expanded) heading.click()
    return hasDetail
  })`), 'each tool call has an expandable summary')
  assert.ok(!await chat.eval(`${calls}.some(el => el.textContent.includes(${JSON.stringify(content.split('\n').at(-1))}))`),
    'tool summaries should not expose the full file content')
  await shot('ai-tools')
  console.log('PASS interleaved SSE, ordered tool results, real file, calculator and follow-up directory round')

  await submit(1)
  await approval()
  await refuse()
  await submit(2)
  await complete(2)
  assert.equal(await chat.eval(`!!document.querySelector('[data-test-markup]')`), false)
  console.log('PASS one-time approval expires, denial stops the turn, invalid calls return errors, markup stays inert')

  await submit(3)
  await approval()
  const beforeStop = count
  await click('stop')
  await wait('stopped while awaiting permission', `${states}.at(-1) === 'stopped' && !${control('allow-once')} && !${control('stop')}`)
  assert.equal(count, beforeStop, 'stop must not continue the provider loop')
  await enableTools(false)
  await submit(4)
  await complete(4)
  console.log('PASS stopping during approval and omitting tools when disabled')

  await enableTools(true)
  await submit(5)
  await approval()
  await click('allow-chat')
  await complete(5)
  // Withhold two revoke acknowledgements, including the retry on send.
  // An unacknowledged selection must not consume the draft or reach the model.
  await chat.eval(`import('./protocol.js').then(async ({request})=>{
    const denied=await request('ai.macroEditor').then(()=>false,e=>e.detail?.includes('未授权'))
    if(!denied)throw Error('chat must not inherit macro assistance privileges')
    await request('ai.history')
    window.failedRevokes=0
    const {services}=(await import('https://modules.invalid/sdk/workspace.js')).contextFor()
    const call=services.call
    services.call=async(...args)=>{
      const result=await call(...args)
      if(args[2]!=='revoke')return result
      if(++window.failedRevokes===2)services.call=call
      throw Object.assign(Error('stateBusy'),{code:'stateBusy'})
    }
  })`)
  await enableTools(false)
  await wait('first revoke rejected','window.failedRevokes===1')
  await enableTools(true)
  const beforeRetry = count
  await fill('composer',questions[6])
  await click('send')
  await wait('retry rejected','window.failedRevokes===2')
  assert.equal(await chat.eval(control('composer')+'.value'),questions[6])
  assert.equal(count,beforeRetry)
  await submit(6)
  await approval()
  await click('allow-chat')
  await complete(6)
  const history = ['success','success','success','denied','error','error','stopped','success','success','success']
  assert.deepEqual(await chat.eval(states), history)
  await close()
  const chats = aiFile(home,'chats')
  const files = (await readdir(chats)).filter(name => name.endsWith('.json'))
  assert.equal(files.length,1)
  const saved = await readFile(path.join(chats,files[0]),'utf8')
  assert.ok(!saved.includes(content.split('\n').at(-1)))
  assert.ok(!saved.includes('"ticket"'))
  console.log('PASS same-file chat approval and revocation when tools are switched off')

  await start(9375)
  if (!await chat.eval(`!!${control('search')}`)) await click('sidebar-toggle')
  await click('chat-item')
  await wait('tool history restored', `${calls}.length === ${history.length}`)
  assert.deepEqual(await chat.eval(states), history)
  assert.ok(!await chat.eval(`!!document.querySelector('[data-test-markup]') || !!${control('allow-once')}`))
  await enableTools(true)
  await submit(7)
  await approval()
  await click('new-chat')
  assert.equal(await chat.eval(toggle),'false')
  if(!await chat.eval(`!!${control('chat-tools-tab')}`)) await click('right-sidebar-toggle')
  const sideClock = `document.querySelector('input[data-side-tool="get_current_time"]')`
  assert.equal(await chat.eval(sideClock+'.checked'),false)
  await chat.eval(sideClock+'.click();true')
  await click('tool-manage')
  await wait('tool list opened',`document.querySelector('#tool-menu:popover-open input[data-tool="get_current_time"]') !== null`)
  assert.ok(await chat.eval(`document.querySelector('input[data-tool="get_current_time"]').checked`))
  await chat.eval(`document.querySelector('#tool-menu').hidePopover();true`)
  await submit(8)
  await complete(8)
  assert.deepEqual(await chat.eval(states),['success','error'])
  await chat.eval(`document.querySelector('.approval-badge').closest('button').click(); true`)
  await approval()
  console.log('PASS pending consent is isolated while a second conversation can use only its selected time tool')
  await refuse()
  console.log('PASS restart restored tool history without re-executing calls or retaining file approval')

  await submit(9)
  await approval()
  await click('allow-chat')
  await until('provider received the authorized read', () => serverError || waiting)
  if (serverError) throw serverError
  await click('new-chat')
  await enableTools(true)
  await submit(10)
  await approval()
  assert.ok(await chat.eval(`import('./protocol.js').then(({request}) =>
    request('ai.configure',{base:'',model:'invalid'}).then(() => false, error => error.code === 'ai'))`))
  await approval()
  assert.ok(!disconnected, 'failed settings save must leave existing work alone')

  const stoppedReply = `!document.querySelector('#settings[open]') && !${control('stop')} && !${control('allow-once')} &&
    [...document.querySelectorAll('[data-author="assistant"]')].at(-1)?.querySelector('.status.stopped')?.textContent.includes('连接设置已更改')`
  await click('settings')
  await click('save-settings')
  await wait('unchanged settings close without interruption', "!document.querySelector('#settings[open]')")
  await approval()
  assert.ok(!disconnected)
  await click('settings')
  await fill('key', 'local-test-key')
  await click('save-settings')
  await wait('affected jobs listed before cancellation', `document.querySelector('.ai-review[open]')?.innerText.includes('1 个正在生成的对话、1 个等待确认的对话')`)
  await chat.eval("document.querySelector('.ai-review button').click()")
  await wait('cancel leaves original settings editable', `!!${control('save-settings')}`)
  await approval()
  assert.ok(!disconnected)
  await click('save-settings')
  await click('confirm-model-change')
  await wait('key change stops pending approval', `${states}.at(-1) === 'stopped' && ${stoppedReply}`)
  await until('key change closes background provider request', () => disconnected)
  await chat.eval(`[...document.querySelectorAll('.chat-item')].find(el => el.title === ${JSON.stringify(questions[0])}).click(); true`)
  await wait('background reply stopped', stoppedReply)
  await fill('composer',questions[11])
  await click('send')
  await click('resend-tools')
  await click('include')
  await approval()
  await click('settings')
  await fill('key', 'local-test-key')
  await click('save-settings')
  await wait('identical key preserves approval', "!document.querySelector('#settings[open]')")
  await approval()
  await click('settings')
  await fill('model', 'other-model')
  await click('save-settings')
  await click('confirm-model-change')
  await wait('model change stops pending approval', `${states}.at(-1) === 'stopped' && ${stoppedReply}`)
  await close()
  if (serverError) throw serverError
  assert.equal(count, rounds.length)
  console.log('PASS unchanged saves and cancelled changes preserve jobs, confirmed changes stop old chats and revoke grants')
} catch (error) {
  if (app) console.error('Tool states:', await chat.eval(states).catch(() => []))
  throw serverError ?? error
} finally {
  server.close()
  server.closeAllConnections()
  try { await app?.close(false) } finally {
    await rm(temp, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 })
  }
}
