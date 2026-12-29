import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtemp, readFile, readdir, realpath, rm, rmdir} from 'node:fs/promises'
import {createServer} from 'node:http'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {createInterface} from 'node:readline'
import {test} from 'node:test'
import {setTimeout as sleep} from 'node:timers/promises'

const root = new URL('./', import.meta.url)
const json = async file => JSON.parse(await readFile(new URL(file, root)))
const hints = (await json('plugin.json')).extensions['local.rmt.workbench'].errorHints
function checkFailure(result, key, timeout = false) {
  assert.ok(Object.hasOwn(hints, key))
  const meta = {'local.rmt/errorHint':key}
  if (timeout) meta['local.rmt/errorCode'] = 'timeout'
  assert.deepEqual(result, {isError:true, content:[{type:'text',text:hints[key]}], _meta:meta})
}
const previewUri = 'rmt://session/preview'
const png = Buffer.from('89504e470d0a1a0a', 'hex')
async function client(t, shots = false) {
  const dir = await mkdtemp(join(tmpdir(), 'rmt-browser-test-'))
  const data = await realpath(await mkdtemp(join(tmpdir(), 'rmt-browser-data-')))
  const child = spawn(process.execPath, ['server.mjs'], {
    cwd:root, env:{...process.env, PLUGIN_INSTANCE_DATA:dir, PLUGIN_DATA:data, BROWSER_ERROR_SHOTS:shots ? '1' : '0'},
    windowsHide:true, stdio:['pipe', 'pipe', 'inherit']
  })
  const closed = once(child, 'close')
  const pending = new Map()
  const logs = []
  let next = 0
  createInterface({input:child.stdout}).on('line', line => {
    const {id, result, error, method, params} = JSON.parse(line)
    if (method === 'notifications/message') {
      assert.equal(id, undefined)
      assert.equal(params.logger, 'browser')
      assert.ok(['error','warning','info'].includes(params.level))
      assert.equal(typeof params.data.message, 'string')
      if (params.data.elapsedMs !== undefined)
        assert.ok(Number.isInteger(params.data.elapsedMs) && params.data.elapsedMs >= 0)
      logs.push(params)
      return
    }
    const waiter = pending.get(id)
    assert.ok(waiter, 'unexpected reply ' + id)
    pending.delete(id)
    clearTimeout(waiter.timer)
    if (error) waiter.reject(new Error(error.message))
    else waiter.resolve(result)
  })
  const send = (method, params, id) => child.stdin.write(JSON.stringify({jsonrpc:'2.0', method, params, id})+'\n')
  function request(method, params) {
    const id = ++next
    const reply = new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('timeout: ' + method)), 30000)
      pending.set(id, {resolve, reject, timer})
      send(method, params, id)
    })
    return reply
  }
  t.after(async () => {
    for (const p of pending.values()) clearTimeout(p.timer)
    child.stdin.end()
    try {
      assert.deepEqual(await closed, [0, null])
      assert.deepEqual(await readdir(dir), [], 'temporary profile survived stdio shutdown')
      await rmdir(dir)
      if (!shots) assert.deepEqual(await readdir(data), [])
      assert.doesNotMatch(JSON.stringify(logs), /private|#disabled|模拟网页|127\.0\.0\.1|rmt-browser-(test|data)-|iVBORw0KGgo/i)
    } finally {
      await rm(data, {recursive:true, force:true, maxRetries:3})
    }
  })
  const init = await request('initialize', {protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'test',version:'1'}})
  assert.equal(init.serverInfo.name, 'rmt-browser')
  assert.equal(init.serverInfo.version,(await json('package.json')).version)
  send('notifications/initialized', {})
  async function raw(name, args = {}) {
    const result = await request('tools/call', {name:'browser_' + name, arguments:args})
    assert.doesNotMatch(JSON.stringify(result), /iVBORw0KGgo|data:image\/png|rmt-browser-data-/)
    return result
  }
  async function call(name, args) {
    const result = await raw(name, args)
    assert.ok(!result.isError, name + ': ' + result.content[0].text)
    assert.deepEqual(JSON.parse(result.content[0].text), result.structuredContent)
    return result.structuredContent
  }
  return {
    dir, data, request, call, raw, logs,
    async preview() {
      const {contents} = await request('resources/read', {uri:previewUri})
      assert.equal(contents.length, 1)
      const {uri, mimeType, blob} = contents[0]
      assert.equal(uri, previewUri)
      assert.equal(mimeType, 'image/png')
      const bytes = Buffer.from(blob, 'base64')
      assert.equal(bytes.toString('base64'), blob)
      assert.deepEqual(bytes.subarray(0, 8), png)
    },
    begin(name, args) {send('tools/call', {name:'browser_' + name, arguments:args}, ++next); return next},
    cancel(requestId) {send('notifications/cancelled', {requestId})}
  }
}

async function fixture(t) {
  const server = createServer((req, res) => {
    res.writeHead(req.url.startsWith('/missing?') ? 404 : 200, {'content-type':'text/html; charset=utf-8'})
    if (req.url === '/editors') return res.end(`<!doctype html><title>未改动</title>
      <section role="button" id="card" style="padding:16px">标题<span hidden>隐藏</span><br>
        <span contenteditable="true" id="editor"><b id="draft">草稿</b><span contenteditable="false"><a id="embedded" href="/private">附件</a></span></span>
        <span contenteditable="plaintext-only">备注</span><textarea>原文</textarea>
        <select><option selected>选项</option></select><span role="textbox">自定义输入</span>
        <span style="visibility:hidden">不可见</span><strong>公开</strong>内容</section>
      <script>
        const card = document.querySelector('#card')
        const selection = getSelection()
        selection.selectAllChildren(document.querySelector('#draft'))
        document.onselectionchange = () => { if (selection.toString() !== '草稿') document.title = '选区已变' }
        new MutationObserver(() => document.title = '网页已变')
          .observe(card, {subtree:true, childList:true, attributes:true, characterData:true})
      </script>`)
    res.end(`<!doctype html><title>模拟网页</title>
      <style>body{margin:0} #name{width:180px;height:40px}</style>
      <input id="name"><button id="submit" onclick="document.querySelector('output').innerText=document.querySelector('#name').value">提交</button>
      <button id="unexpected" onclick="throw new Error('private click')">异常</button>
      <output></output><label for="secret">口令</label><input type="password" id="secret"><input type="file" id="upload">
      <a href="file:///C:/unavailable" id="file">禁止</a><a href="/next" id="next">下一页</a>
      <ul><li>甲</li><li>乙</li></ul>
      <input id="disabled" disabled><input id="invisible" hidden>`)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => {server.close(); server.closeAllConnections()})
  return 'http://127.0.0.1:' + server.address().port + '/'
}

test('manifest, stdio discovery and invalid inputs never launch a browser', async t => {
  const {request, raw, call, dir} = await client(t)
  const {tools} = await request('tools/list')
  const settings = (await json('plugin.json')).extensions['local.rmt.workbench']
  for (const [key, text] of Object.entries(hints)) {
    assert.match(key, /^[a-zA-Z0-9_-]{1,64}$/)
    assert.match(text, /^[^\r\n]{1,160}$/)
  }
  checkFailure(await raw('fill',{selector:'#private', text:'private input'}), 'tab_missing')
  assert.deepEqual(settings.services.browser, {instance:'isolated',concurrency:1,sessionPreview:true})
  const open = tools.find(tool => tool.name === 'browser_open')
  assert.deepEqual(open.inputSchema.required, ['url'])
  assert.deepEqual(open.inputSchema.properties.engine.enum.toSorted(), ['auto','chrome','chromium','moli','msedge'])
  assert.deepEqual(open.inputSchema.properties.mode.enum.toSorted(), ['headed','headless'])
  for (const option of [{engine:'private.exe'}, {mode:'hidden'}, {mode:true}, {engine:null}])
    checkFailure(await raw('open', {url:'http://localhost', ...option}), 'arguments_invalid')
  assert.equal(tools.length, 10)
  assert.equal(Object.keys(settings.tools).length, tools.length)
  for (const tool of tools) {
    assert.equal(settings.toolMetadata['local.rmt.actions.v1']['browser/' + tool.name].macro, true)
    assert.equal(tool.inputSchema.additionalProperties, false)
    assert.ok(Object.keys(tool.outputSchema.properties).length)
    assert.equal(tool.annotations.openWorldHint, true)
    assert.equal(tool.annotations.destructiveHint, !tool.annotations.readOnlyHint)
  }
  for (const url of ['file:///C:/', 'javascript:alert(1)', 'data:,test', 'edge://settings', 'https://a:b@localhost/'])
    checkFailure(await raw('open', {url}), 'url_invalid')
  for (const [name, args] of [
    ['open',{url:'http://localhost',profile:'outside'}], ['pick',{x:2}], ['extract',{selector:'body', limit:0}],
    ['click',{selector:'body >> nth=0'}], ['wait',{selector:'html',timeout_ms:30000}], ['eval',{script:'1'}]
  ]) assert.equal((await raw(name,args)).isError, true)
  assert.deepEqual(await call('tabs'), {current:null,tabs:[]})
  assert.deepEqual(await readdir(dir), [])
})

test('real browser, local HTML only, stateful operations and EOF during active wait', async t => {
  const url = await fixture(t)
  const {raw, call, begin, dir, preview} = await client(t)
  const engine = process.env.BROWSER_ENGINE ?? 'auto'
  const mode = process.env.BROWSER_MODE ?? 'headless'
  const first = await call('open', {url, engine, mode})
  assert.equal(first.title, '模拟网页')
  assert.equal(first.status, 200)
  assert.equal(first.engine, engine)
  assert.equal(first.mode, mode)
  if (engine !== 'moli')
    assert.ok((await readdir(dir, {recursive:true})).some(f => f.includes('dev_profile')))
  await preview()
  checkFailure(await raw('open', {url, mode:mode === 'headed' ? 'headless' : 'headed'}), 'session_config')
  checkFailure(await raw('open', {url, engine:engine === 'moli' ? 'chrome' : 'moli', tab_id:first.tab_id}), 'session_config')
  await preview()
  assert.deepEqual((await call('tabs')).tabs.map(tab => tab.tab_id), [first.tab_id])
  const pick = await call('pick', {x:10, y:10})
  assert.equal(pick.selector, '#name')
  assert.ok((await call('pick')).items.some(i => i.selector === '#submit'))
  assert.equal((await call('find', {selector:'li'})).count, 2)
  assert.equal((await call('find', {selector:'#missing'})).found, false)
  for (const name of ['click','wait']) checkFailure(await raw(name, {selector:'li'}), 'element_multiple')
  checkFailure(await raw('find', {selector:'[private input'}), 'selector_invalid')
  checkFailure(await raw('wait', {selector:'//[private', by:'xpath'}), 'selector_invalid')
  for (const selector of ['#upload', '#secret'])
    checkFailure(await raw('click', {selector}), 'input_restricted')
  checkFailure(await raw('click', {selector:'#file'}), 'link_restricted')
  for (const selector of ['#secret','label'])
    checkFailure(await raw('fill', {selector,text:'blocked'}), 'input_restricted')
  checkFailure(await raw('fill', {selector:'output',text:'blocked'}), 'not_editable')
  await call('fill', {selector:pick.selector, text:'模拟输入'})
  await call('click', {selector:'//button[@id="submit"]',by:'xpath'})
  assert.equal((await call('wait', {selector:'output',text:'模拟输入'})).matched, true)
  assert.equal((await call('find', {selector:'output'})).element.text, '模拟输入')
  const rows = await call('extract', {selector:'li',limit:1})
  assert.equal(rows.items[0].text, '甲')
  assert.equal(rows.truncated, true)
  assert.equal((await call('extract', {selector:'#next'})).items[0].href, url+'next')
  const timeout = await raw('wait', {selector:'#missing',timeout_ms:80})
  checkFailure(timeout, 'wait_state_timeout', true)
  checkFailure(await raw('wait', {selector:'output', text:'private text',timeout_ms:80}), 'wait_text_timeout', true)
  const second = await call('open', {url:url+'second'})
  assert.notEqual(second.tab_id, first.tab_id)
  assert.equal((await call('tabs')).current, second.tab_id)
  await call('open', {tab_id:second.tab_id, url:url+'changed'})
  assert.equal((await call('tabs')).tabs.length, 2)
  await call('switch', {tab_id:first.tab_id})
  assert.equal((await call('find', {selector:'output'})).element.text, '模拟输入')
  await call('close', {tab_id:second.tab_id})
  checkFailure(await raw('switch', {tab_id:second.tab_id}), 'tab_missing')
  begin('wait', {selector:'#absent',timeout_ms:20000})
  await preview()
  checkFailure(await raw('tabs'), 'busy')
})

test('find, extract and both pick modes omit editable subtrees without changing the page or selection', async t => {
  const url = await fixture(t)
  const {call} = await client(t)
  await call('open', {url:url+'editors'})
  const card = (await call('find', {selector:'#card'})).element
  assert.equal(card.text, '标题\n公开内容')
  assert.equal((await call('extract', {selector:'//body', by:'xpath'})).items[0].text, card.text)
  const {items} = await call('extract', {selector:'#editor,#draft,#embedded,option'})
  assert.equal(items.length, 4)
  for (const item of items) {
    assert.equal(item.text, '')
    assert.equal(item.href, undefined)
  }
  const listed = (await call('pick')).items
  assert.equal(listed.find(item => item.selector === '#card').text, card.text)
  assert.doesNotMatch(JSON.stringify(listed), /草稿|附件|private/)
  const hit = await call('pick', {x:card.x+4, y:card.y+4})
  assert.equal(hit.selector, '#card')
  assert.equal(hit.text, card.text)
  assert.equal((await call('tabs')).tabs[0].title, '未改动')
  await call('fill', {selector:'#editor', text:'新草稿'})
  assert.equal((await call('find', {selector:'#card'})).element.text, card.text)
})

test('HTTP warnings and opt-in failure screenshots stay separate from tool results and previews', async t => {
  const url = await fixture(t)
  const {call, raw, data, logs, preview} = await client(t, true)
  const page = await call('open', {url:url+'missing?private=foo'})
  assert.equal(page.status, 404)
  assert.ok(logs.some(log => log.level === 'warning' && log.data.message.includes('HTTP 404')))
  await call('click', {selector:'#unexpected'})
  for (let i = 0; i < 20 && !logs.some(l => l.data.message.includes('脚本')); i++) await sleep(50)
  assert.ok(logs.some(l => l.level === 'warning' && l.data.message.includes('脚本')))
  await call('fill', {selector:'#name', text:'private input'})
  await preview()
  assert.deepEqual(await readdir(data), [])
  checkFailure(await raw('fill', {selector:'#secret', text:'private input'}), 'input_restricted')
  await preview()
  const folder = join(data, 'browser-errors')
  const files = await readdir(folder)
  assert.equal(files.length, 1)
  assert.match(files[0], /^rmt-browser-[a-f0-9-]+\.png$/)
  assert.deepEqual((await readFile(join(folder, files[0]))).subarray(0, 8), png)
  assert.ok(logs.some(log => log.level === 'info' && log.data.message.includes('browser-errors')))
  assert.ok(!JSON.stringify(logs).includes(files[0]))
})

test('failed actions distinguish absent, hidden and disabled elements without exposing input', async t => {
  const url = await fixture(t)
  const {call,raw,logs} = await client(t)
  await call('open', {url:url+'?private=foo'})
  checkFailure(await raw('click',{selector:'#absent'}), 'element_missing', true)
  checkFailure(await raw('click',{selector:'#invisible'}), 'element_hidden', true)
  checkFailure(await raw('fill',{selector:'#disabled',text:'private input'}), 'element_disabled', true)
  const failures = logs.filter(entry => entry.level === 'error').map(entry => entry.data)
  assert.deepEqual(failures.map(entry => entry.message), [
    '点击网页元素｜失败。' + hints.element_missing,
    '点击网页元素｜失败。' + hints.element_hidden,
    '填写网页输入框｜失败。' + hints.element_disabled
  ])
  assert.ok(failures.every(entry => Number.isInteger(entry.elapsedMs)))
})

test('two live clients have disjoint tab identities and browser state', async t => {
  const url = await fixture(t)
  const [a,b] = await Promise.all([client(t),client(t)])
  const [one,two] = await Promise.all([a.call('open',{url}), b.call('open',{url})])
  assert.notEqual(one.tab_id, two.tab_id)
  assert.equal((await b.raw('close',{tab_id:one.tab_id})).isError, true)
  await a.call('fill',{selector:'#name', text:'甲'})
  await a.call('click',{selector:'#submit'})
  assert.equal((await b.call('find',{selector:'output'})).element.text, '')
  assert.equal((await a.call('tabs')).current, one.tab_id)
})

test('only cancellation of the active request tears down the session and profile', async t => {
  const url = await fixture(t)
  const {begin, cancel, raw, call, dir} = await client(t)
  const {tab_id} = await call('open', {url})
  const id = begin('wait', {selector:'#absent',timeout_ms:20000})
  cancel(id-1)
  assert.equal((await raw('tabs')).isError, true)
  cancel(id)
  const deadline = Date.now()+7000
  while ((await raw('tabs')).isError) {
    assert.ok(Date.now() < deadline, 'cancel failed to interrupt the wait')
    await sleep(50)
  }
  assert.deepEqual(await call('tabs'), {current:null,tabs:[]})
  assert.deepEqual(await readdir(dir), [])
  assert.notEqual((await call('open', {url})).tab_id, tab_id)
  assert.equal((await raw('switch', {tab_id})).isError, true)
})
