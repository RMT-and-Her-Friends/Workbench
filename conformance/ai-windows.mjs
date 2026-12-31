// Standalone workbench, one real Windows process at a time. No external provider or user key.
import {aiFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { mkdir, mkdtemp, readdir, readFile, rename, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { getTargets, launch, root, setValue, sleep, until } from './windows.mjs'

const model = 'local-chat'
const key = 'sk-test-' + randomUUID()
const privateDetail = 'private-provider-detail-' + randomUUID()
const first = '用 JavaScript 给数组去重'
const follow = '会保留原来的顺序吗？'
const second = '周末徒步清单'
const shorten = '长'.repeat(4500)
const followUp = '好'
const restored = '再写一个测试用例'
const intro = '可以用 `Set` 去掉重复项，再把结果展开成数组。'
const code = 'const unique = values => [...new Set(values)]'
const example = '\n\n```javascript\n' + code + '\n\nunique([3, 1, 3, 2]) // [3, 1, 2]\n```'
const interrupted = '正在检查示例'
const answer = '会。重复出现的数字只保留第一次出现的位置，所以结果是 `[3, 1, 2]`。'
const checklist = '带上饮用水、地图和雨衣。'
const testCase = '重复值输入两次，结果中应该只保留一项。'
const history = [first, intro + example, follow]
const requests = [
  { context: [first], gated: true },
  { context: history, stop: true },
  { context: history, text: answer },
  { context: [second], error: true },
  { context: [second], text: checklist },
  { context: [second, checklist, shorten], text: '截断的片段', reason: 'length' },
  { context: [second, checklist], next: followUp, text: '过滤的片段', reason: 'content_filter' },
  { context: [second, checklist], next: followUp, text: checklist },
  { context: [...history, answer, restored], text: testCase },
]
let modelRequests = 0
let completions = 0
let finishFirst
let cancelled = false
let serverError

// Wait for visible partial text before sending the rest. A buffered response
// cannot pass this test. The interrupted request never sends a finish marker.
function stream(res, step) {
  res.writeHead(200, { 'Content-Type': 'text/event-stream; charset=utf-8', 'Cache-Control': 'no-cache' })
  const chunk = (content, reason = null) => res.write('data: ' + JSON.stringify({
    id: 'chatcmpl-local', object: 'chat.completion.chunk', model,
    choices: [{ index: 0, delta: { content }, finish_reason: reason }],
  }) + '\r\n\r\n')
  const finish = text => {
    chunk(text)
    if (step.reason) chunk('', step.reason)
    res.end('data: [DONE]\r\n\r\n')
  }
  if (step.gated) {
    chunk(intro)
    finishFirst = () => finish(example)
  } else if (step.stop) {
    // Stop must also interrupt a blocked read with no further deltas.
    chunk(interrupted)
    res.on('close', () => { cancelled = true })
  } else finish(step.text)
}

const server = createServer(async (req, res) => {
  try {
    assert.ok(req.headers.authorization === 'Bearer ' + key, 'expected the isolated test credential')
    if (req.url === '/v1/models') {
      assert.equal(req.method, 'GET')
      modelRequests++
      res.writeHead(200, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ object: 'list', data: [{ id: model, object: 'model' }, { id: 'other-model', object: 'model' }] }))
      return
    }
    assert.equal(req.url, '/v1/chat/completions')
    assert.equal(req.method, 'POST')
    assert.match(req.headers['content-type'] ?? '', /^application\/json/i)
    const body = []
    for await (const part of req) body.push(part)
    const { model: selected, stream: streaming, messages } = JSON.parse(Buffer.concat(body).toString())
    assert.equal(selected, model)
    assert.equal(streaming, true)
    const step = requests[completions]
    assert.ok(step, 'unexpected extra completion')
    const turns = messages.filter(m => m.role !== 'system').map(m => [m.role, m.content])
    const expected = step.context.map((text, i) => [i % 2 ? 'assistant' : 'user', text])
    if (step.next) expected.push(['user', step.next])
    assert.deepEqual(turns, expected,
      'request ' + (completions + 1) + ' must contain only this chat and no stale retry text')
    completions++
    if (step.error) {
      res.writeHead(401, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ error: { message: privateDetail, type: 'authentication_error' } }))
      return
    }
    if(completions===3&&process.argv.includes('--reconnect'))await retryGate.promise
    stream(res, step)
  } catch (error) {
    serverError ??= error
    if (!res.headersSent) res.writeHead(400)
    res.end()
  }
})

const retryGate=Promise.withResolvers()
const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-ai-e2e-'))
const shots = process.env.RMT_ARCHITECTURE_DESKTOP
  ? path.join(home, 'screenshots') : path.join(root, 'dist', 'screenshots')
let app,chat
const selector = role => '[data-role="' + role + '"]'
const visible = role => `[...document.querySelectorAll('${selector(role)}')].filter(el => el.getClientRects().length)`
const controls = role => `${visible(role)}.find(el => !el.disabled)`
const field = role => `document.querySelector('${selector(role)}')`
const wait = (label, expression) => chat.wait(expression, { label })
const fill = (role, value) => setValue(chat, selector(role), value)
async function click(role) {
  const find = controls(role)
  await wait(role + ' ready', `!!${find}`)
  await chat.eval(`${find}.click(); true`)
}
async function selectModel(id) {
  await click('model-picker')
  const name = JSON.stringify(id)
  const choice = `${visible('model-choice')}.find(el => !el.disabled && el.textContent.includes(${name}))`
  await wait('model choice ' + id, `!!${choice}`)
  await chat.eval(`${choice}.click(); true`)
  await wait('selected model ' + id, `${field('model-picker')}.textContent.includes(${name})`)
}
async function shot(name) {
  await sleep(220)
  const { result } = await app.main.send('Page.captureScreenshot', { format: 'png' })
  assert.ok(result?.data, 'missing screenshot ' + name)
  await writeFile(path.join(shots, name + '.png'), Buffer.from(result.data, 'base64'))
}
async function start(port) {
  assert.equal((await getTargets(port)).length, 0, 'debug port is occupied')
  app = await launch({ home, port })
  chat = await app.main.workspace('rmt-chat')
  assert.equal(app.child.exitCode, null)
  await wait('empty conversation ready', `!!${field('composer')} && !${visible('message')}.length`)
}
async function close() {
  await app.main.eval('window.rmtRequestClose(); true').catch(() => {})
  const result = await app.close(false)
  app = undefined
  assert.equal(result?.code, 0, 'workbench must exit cleanly before restarting')
}
async function checkStorage() {
  const json = (await readdir(home, { recursive: true, withFileTypes: true }))
    .filter(file => file.isFile() && /\.json$/i.test(file.name))
    .map(file => path.join(file.parentPath, file.name))
  assert.ok(json.includes(aiFile(home,'settings.json')), 'settings persisted in the isolated profile')
  assert.ok(json.some(file => path.dirname(file) === aiFile(home,'chats')), 'chat persisted')
  for (const file of json) {
    const bytes = await readFile(file)
    assert.ok(!bytes.includes(key) && !bytes.includes(Buffer.from(key, 'utf16le')),
      'plaintext API key in ' + path.relative(home, file))
    assert.ok(!bytes.includes(privateDetail), 'raw provider error in ' + path.relative(home, file))
  }
}

async function submit(prompt) {
  const before = completions
  if (prompt) {
    await fill('composer', prompt)
    await click('send')
  } else await click('retry')
  await until('completion request ' + (before + 1), () => serverError || completions > before)
  if (serverError) throw serverError
}
const assistant = `${visible('message')}.filter(el => el.dataset.author === 'assistant').at(-1)`
const users = `${visible('message')}.filter(el => el.dataset.author === 'user').map(el => el.textContent)`
const lastStatus = `${visible('message-status')}.at(-1)?.textContent`
async function reply(text) {
  await wait('assistant text ' + text, `${assistant}?.textContent.includes(${JSON.stringify(text)})`)
}
async function done() {
  await wait('stream finished', `!${visible('stop')}.length && !!${controls('retry')}`)
}
async function selectChat(label) {
  const item = `${visible('chat-item')}.find(el => el.textContent.includes(${JSON.stringify(label)}))`
  await wait('chat listed ' + label, `!!${item}`)
  await chat.eval(`${item}.click(); true`)
  await wait('chat loaded ' + label, `${users}[0]?.includes(${JSON.stringify(label)})`)
}
async function deleteChat() {
  await click('delete-chat')
  await click('confirm-delete')
}

try {
  await mkdir(shots, { recursive: true })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const base = 'http://127.0.0.1:' + server.address().port + '/v1'

  await start(9371)
  await shot('ai-home')
  await fill('composer', first)
  await click('send')
  await wait('unconfigured send opens settings', `!!${controls('base')}`)
  // Reopen before the queued close event runs. It must not clear the new key.
  assert.equal(await chat.eval(`new Promise(resolve=>{
    const dialog=document.querySelector('#settings[open]')
    dialog.addEventListener('close',()=>queueMicrotask(()=>resolve(dialog.open && ${field('key')}.value==='new-test-input')),{once:true})
    dialog.querySelector('footer [data-dismiss]').click()
    ${field('settings')}.click()
    ${field('key')}.value='new-test-input'
    ${field('key')}.dispatchEvent(new Event('input'))
  })`),true)
  await chat.eval(`new Promise(resolve=>{
    const dialog=document.querySelector('#settings[open]')
    dialog.addEventListener('close',()=>resolve(true),{once:true})
    dialog.querySelector('footer [data-dismiss]').click()
  })`)
  await wait('cancel returns to draft', `!${visible('save-settings')}.length`)
  assert.equal(await chat.eval(`${field('composer')}.value`), first)
  assert.equal(await chat.eval(`${visible('message')}.length`), 0, 'unconfigured draft must not become a message')
  assert.equal(completions, 0, 'unconfigured send must not start a completion')
  await fill('composer', '')
  console.log('PASS unconfigured send opens settings and cancelling retains the unsent draft')

  await click('settings')
  await wait('settings inputs', `!!${controls('base')} && ${field('key')}?.type === 'password'`)
  await fill('base', base)
  await fill('key', key)
  await click('fetch-models')
  await until('model discovery', () => serverError || modelRequests)
  if (serverError) throw serverError
  await wait('first model selected', `${field('model')}?.value === ${JSON.stringify(model)}`)
  await shot('ai-settings')
  await click('save-settings')
  await wait('settings closed', `!${visible('save-settings')}.length`)
  console.log('PASS initial empty page, local authenticated model discovery and settings')

  await selectModel('other-model')
  await selectModel(model)
  await submit(first)
  await reply('去掉重复项')
  console.log('PASS model switching retains the credential for the original model')
  assert.ok(await chat.eval(`!!${controls('stop')}`), 'partial text must render during streaming')
  const sidebar = await chat.eval(`import('./protocol.js').then(({request})=>request('ai.history'))`)
  assert.equal(sidebar.chats.length, 1)
  assert.ok(!('messages' in sidebar.chats[0]), 'the sidebar must not transfer the full conversation')
  finishFirst()
  await done()
  console.log('PASS refreshing the sidebar reads summaries without interrupting the active stream')
  await wait('Markdown code block', `[...${assistant}.querySelectorAll('pre code')].some(el => el.textContent.includes(${JSON.stringify(code)}))`)
  await shot('ai-chat')

  await submit(follow)
  await reply(interrupted)
  // Fail one stop before dispatch. A real stop can independently settle via the service event.
  await chat.eval(`import('./protocol.js').then(async ({request}) => {
    await request('ai.history')
    const {services}=(await import('https://modules.invalid/sdk/workspace.js')).contextFor()
    const call=services.call
    services.call=async(...args)=>{
      if(args[2]!=='stop')return call(...args)
      services.call=call
      throw Object.assign(Error('stateBusy'),{code:'stateBusy'})
    }
    ${field('stop')}.click()
    return true
  })`)
  await wait('failed acknowledgement keeps stop available',
    `!!${controls('stop')} && document.querySelector('.toast').textContent.includes('未能确认停止')`)
  assert.ok(!await chat.eval(`${assistant}.textContent.includes('已停止生成')`))
  await click('stop')
  await wait('stopped status', `${lastStatus}?.includes('已停止')`)
  await until('stopping closes the provider stream', () => cancelled)
  await submit()
  if(process.argv.includes('--reconnect')){
    const snapshot=()=>app.main.eval("import('./protocol.js').then(async m=>(await m.request('tasks.snapshot',{})).active.map(t=>t.id))")
    const before=await snapshot()
    assert.equal(before.length,1)
    await app.main.eval("window.priorPage=true;setTimeout(()=>location.reload(),10);true")
    await app.main.wait("!window.priorPage&&document.documentElement.dataset.ready==='true'")
    chat=await app.main.workspace('rmt-chat')
    await click('chat-item')
    await wait('retry still generating',visible('stop')+'.length===1')
    assert.deepEqual(await snapshot(),before)
    retryGate.resolve()
    console.log('PASS retry keeps its running ID and reconnects without another model request')
  }
  await reply('第一次出现的位置')
  await done()
  assert.equal(await chat.eval(`${users}.length`), 2, 'retry must not duplicate the user turn')
  assert.ok(!await chat.eval(`${visible('message')}.some(el => el.textContent.includes(${JSON.stringify(interrupted)}))`))
  console.log('PASS visible Chinese stream, Markdown, context, cancellation and clean retry')

  await click('new-chat')
  await wait('new chat is blank', `!${visible('message')}.length && !${field('composer')}.value`)
  await submit(second)
  await done()
  await wait('sanitized provider error', `/密钥|拒绝访问|401/.test(${lastStatus})`)
  assert.ok(!await chat.eval(`document.body.textContent.includes(${JSON.stringify(privateDetail)})`),
    'the raw provider response must not be shown')
  await submit()
  await reply(checklist)
  await done()
  assert.equal(await chat.eval(`${users}.length`), 1)
  console.log('PASS isolated new chat, sanitized HTTP failure and retry')
  await submit(shorten)
  await reply('截断的片段')
  await done()
  await wait('incomplete answer', `${lastStatus}?.includes('长度上限')`)
  await submit(followUp)
  await reply('过滤的片段')
  await done()
  await wait('filtered answer', `${lastStatus}?.includes('内容过滤')`)
  await submit()
  await reply(checklist)
  await done()
  assert.equal(await chat.eval(`${users}.length`), 3)
  console.log('PASS truncated and filtered answers stay out of follow-up and retry context')

  if (!await chat.eval(`!!${controls('search')}`)) await click('sidebar-toggle')
  await wait('two conversations', `${visible('chat-item')}.length === 2`)
  await fill('search', '去重')
  await wait('matching conversation only', `${visible('chat-item')}.length === 1 && ${visible('chat-item')}[0].textContent.includes('去重')`)
  await selectChat(first)
  await reply('第一次出现的位置')
  await fill('search', '')
  await selectChat(second)
  await reply(checklist)
  await deleteChat()
  await wait('only first chat survives deletion', `${visible('chat-item')}.length === 1 && ${visible('chat-item')}[0].textContent.includes('去重')`)
  await close()
  await checkStorage()
  console.log('PASS conversation search, switching, deletion and no plaintext key in JSON')

  await start(9372)
  if (!await chat.eval(`!!${controls('search')}`)) await click('sidebar-toggle')
  await wait('deleted conversation stays deleted', `${visible('chat-item')}.length === 1`)
  await fill('search', '第一次出现的位置')
  await wait('search unread message body on disk', `${visible('chat-item')}.length === 1 && ${visible('chat-item')}[0].textContent.includes('去重')`)
  await fill('search', '')
  await selectChat(first)
  await reply('第一次出现的位置')
  await submit(restored)
  await reply(testCase)
  await done()
  // Hold the first save receipt while another rename is requested. Reject
  // the second save before dispatch and check the close-time retry.
  const dir=aiFile(home,'chats')
  const chatFile=path.join(dir,(await readdir(dir)).find(name=>name.endsWith('.json')))
  await chat.eval(`import('./protocol.js').then(async ({request}) => {
    await request('ai.history')
    const {services}=(await import('https://modules.invalid/sdk/workspace.js')).contextFor()
    const call=services.call
    services.call=async(...args)=>{
      if(args[2]==='put'||(args[2]==='rename'&&args[3]?.messages))throw Error('重命名不得提交正文')
      if(args[2]==='rename'&&window.rejectNextSave){
        services.call=call
        throw Object.assign(Error('保存尚未派发'),{code:'notDispatched',detail:'保存尚未派发'})
      }
      const result=await call(...args)
      if(args[2]!=='rename')return result
      if(window.releaseSave)throw Error('overlapping saves for one chat')
      await new Promise(resolve=>{window.releaseSave=()=>{window.rejectNextSave=true;resolve()}})
      return result
    }
    for(const title of ['earlier','latest']){
      ${field('rename')}.click()
      document.querySelector('#action input').value=title
      ${field('confirm-rename')}.click()
    }
  })`)
  await wait('first write receipt held','!!window.releaseSave')
  const saved=JSON.parse(await readFile(chatFile,'utf8'))
  assert.equal(saved.title,'earlier')
  await chat.eval('window.releaseSave();true')
  await wait('second save not dispatched',`!${field('check-save')}.hidden && ${field('check-save')}.textContent==='核对保存'`)
  assert.equal(JSON.parse(await readFile(chatFile,'utf8')).title,'earlier')
  await close()
  assert.equal(JSON.parse(await readFile(chatFile,'utf8')).title,'latest')
  console.log('PASS stop acknowledgement failure and serialized save retry on close')

  // A revision conflict is different. Even restoring the previous file
  // cannot authorize an automatic overwrite of that conversation.
  await start(9372)
  if (!await chat.eval(`!!${controls('search')}`)) await click('sidebar-toggle')
  await wait('latest saved rename',`${visible('chat-item')}[0]?.textContent.includes('latest')`)
  await chat.eval(`${visible('chat-item')}[0].click();true`)
  await wait('latest reopened',`${users}[0]?.includes(${JSON.stringify(first)})`)
  const original=await readFile(chatFile)
  await rename(chatFile,chatFile+'.held')
  await click('rename')
  await chat.eval('document.querySelector("#action input").value="conflict";true')
  await click('confirm-rename')
  await wait('missing revision blocked write',`!${field('check-save')}.hidden && ${field('check-save')}.textContent==='处理冲突'`)
  await rename(chatFile+'.held',chatFile)
  assert.equal(await app.main.eval('window.rmtRequestClose()'),false)
  await app.main.wait('!!document.querySelector("#action[open] [data-role=exit]")')
  assert.deepEqual(await readFile(chatFile),original)
  await app.main.eval('document.querySelector("#action[open] [data-role=exit]").click();true').catch(()=>{})
  assert.equal((await app.close(false))?.code,0)
  app=undefined
  assert.deepEqual(await readFile(chatFile),original)
  console.log('PASS unresolved revision conflict vetoes automatic exit and never overwrites restored bytes')
  await checkStorage()
  if (serverError) throw serverError
  assert.equal(completions, requests.length)
  console.log('PASS clean restart restores settings, credential and exact conversation context')
} catch (error) {
  if (app && !app.main.closed) {
    const roles = await chat.eval(`[...document.querySelectorAll('[data-role]')].filter(el => el.getClientRects().length).map(el => el.dataset.role)`).catch(() => [])
    console.error('Visible controls:', roles)
  }
  throw serverError ?? error
} finally {
  server.close()
  server.closeAllConnections()
  try { await app?.close(false) } finally {
    await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 })
  }
}
