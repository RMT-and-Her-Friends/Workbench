// A real append to a disposable file succeeds, then the local provider fails.
// Neither recovery nor a second failed summary may run the write again.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {mkdtemp, readFile, rm, writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets, launch, policySource, setValue, until} from './windows.mjs'

const temp = await mkdtemp(path.join(os.tmpdir(),'rmt-ai-recovery-'))
const home = path.join(temp,'profile')
const file = path.join(temp,'append.txt')
const question = '在测试文件末尾追加一行'
const marker = 'fixture-private-row\n'
const requests = []
const summaryGate=Promise.withResolvers()
const model = 'fixture'
const call = {id:'one',type:'function',function:{name:'append_file',arguments:JSON.stringify({path:file,content:marker})}}
const server = createServer(async (req,res) => {
  if (req.method === 'GET') {
    res.writeHead(200,{'Content-Type':'application/json'})
    return res.end(JSON.stringify({data:[{id:model},{id:'another'}]}))
  }
  const chunks = []
  for await (const part of req) chunks.push(part)
  const n = requests.push(JSON.parse(Buffer.concat(chunks)))
  if (n === 2) {
    res.writeHead(200,{'Content-Type':'text/event-stream'})
    return res.end('data: '+JSON.stringify({choices:[{index:0,delta:{content:'仅本机片段-8624'},finish_reason:null}]})+'\n\n'+
      'data: '+JSON.stringify({choices:[{index:0,delta:{},finish_reason:'length'}]})+'\n\ndata: [DONE]\n\n')
  }
  if(n===4&&process.argv.includes('--reconnect'))await summaryGate.promise
  if (n === 5) return // keep the next chat running for the model picker check
  const wantsWrite = n === 1 || n === 3
  const message = wantsWrite ? {role:'assistant',content:null,tool_calls:[call]} :
    {role:'assistant',content:'上一次追加已成功。'}
  res.writeHead(200,{'Content-Type':'application/json'})
  res.end(JSON.stringify({id:'test',object:'chat.completion',model,
    choices:[{index:0,message,finish_reason:wantsWrite?'tool_calls':'stop'}]}))
})
let app,chat,source
const el = role => 'document.querySelector("[data-role='+role+']")'
const wait = expr => chat.wait(expr)
const ui = expr => chat.eval(expr)
const fill = (role,value) => setValue(chat,'[data-role='+role+']',value)
async function click(role) {
  await wait(el(role)+'?.getClientRects().length && !'+el(role)+'.disabled')
  await ui(el(role)+'.click()')
}
async function attach() {
  chat=await app.main.workspace('rmt-chat')
  await wait(el('model-picker')+'?.disabled===false')
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  const id=await policySource(chat,'ai','interactive')
  if(source)assert.equal(id,source,'the installed caller changed on restart')
  source=id
  const {caller,callerStamp,policy}=await ui(`import('./protocol.js').then(async ({request})=>{
    const {tools,policyDomains}=await request('tools.catalog')
    const domain=policyDomains.find(d=>d.id===${JSON.stringify(id)})
    const tool=tools.find(t=>t.name==='append_file')
    return {...domain,policy:tool.policies[domain.id]}
  })`)
  const provider=await app.main.eval("import('./protocol.js').then(async({request})=>(await request('services.list')).find(s=>s.name==='ai'))")
  assert.equal(caller,provider.plugin)
  assert.equal(callerStamp,provider.stamp)
  assert.ok(policy.approval&&!policy.blocked,'one-time consent must never persist as a tool grant')
}
async function start() {
  await until('free debugging port',async()=>!(await getTargets(9396)).length)
  app = await launch({home,port:9396})
  await attach()
}
async function close() {
  assert.equal((await app.close()).code,0)
  app = null
}
try {
  await writeFile(file,'')
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  await start()
  await click('settings')
  await fill('base','http://127.0.0.1:'+server.address().port+'/v1')
  await fill('model',model)
  await click('save-settings')
  await wait('!document.querySelector("#settings[open]")')
  await click('tool-toggle')
  await wait('!!document.querySelector(\'#tool-menu:popover-open input[data-tool="append_file"]\')')
  await ui('document.querySelector(\'input[data-tool="append_file"]\').click()')
  await click('tool-done')
  await fill('composer',question)
  await click('send')
  await click('allow-once')
  await wait(el('recover-tools')+' && '+el('tool-call')+'.dataset.state==="success"')
  if(app.denyNextReview){
    const review=app.reviews.findLast(r=>r.kind==='decision')
    assert.ok(review?.text.includes('append_file')&&review.text.includes('仅此一次'),review?.text)
  }
  assert.deepEqual(requests[0].tools.map(tool=>tool.function.name),['append_file'])
  assert.equal(JSON.parse(requests[1].messages.at(-1).content).ok,true)
  assert.equal(await readFile(file,'utf8'),marker)
  await click('edit-prompt')
  await click('send')
  await wait(el('summarize-tools')+' && '+el('resend-tools'))
  assert.equal(requests.length,2)
  await ui('document.querySelector(".ai-review button").click()')
  await wait('!document.querySelector(".ai-review")')
  assert.equal(await ui(el('composer')+'.value'),question)
  await click('send')
  await click('summarize-tools')
  await until('summary received by provider',()=>requests.length>=3)
  await wait('!document.querySelector(".ai-review") && '+el('recover-tools')+' && '+el('stop')+'.hidden')
  assert.equal(requests.length,3)
  assert.equal(await ui('document.querySelectorAll("[data-role=tool-call]").length'),1)
  assert.equal(await readFile(file,'utf8'),marker)
  console.log('PASS append succeeded once, cancelled retry retained draft, unsolicited tool request during summary blocked')
  await close()
  await start()
  await click('chat-item')
  // Opening a history row is asynchronous. Typing before it loads deliberately
  // cancels navigation so that the draft stays in its original conversation.
  await wait(el('recover-tools')+'?.getClientRects().length')
  await fill('composer','另一条未发送草稿')
  await click('recover-tools')
  await click('summarize-tools')
  if(process.argv.includes('--reconnect')){
    await until('summary in flight',()=>requests.length===4)
    await app.main.eval("window.priorPage=true;setTimeout(()=>location.reload(),10);true")
    await app.main.wait("!window.priorPage&&document.documentElement.dataset.ready==='true'")
    await attach()
    await click('chat-item')
    await wait('!'+el('stop')+'.hidden')
    summaryGate.resolve()
    console.log('PASS summary reattached to the original execution after reload')
  }
  await wait('document.querySelector(".answer")?.textContent.includes("上一次追加已成功") && '+el('stop')+'.hidden')
  assert.equal(await ui(el('composer')+'.value'),'另一条未发送草稿')
  assert.equal(await ui('document.querySelectorAll("[data-author=user]").length'),1)
  assert.equal(await ui('document.querySelectorAll("[data-role=tool-call]").length'),1)
  assert.equal(requests.length,4)
  await wait('document.querySelector(".interrupted-answer")?.textContent.includes("仅本机片段-8624")')
  for (const request of requests.slice(2)) {
    assert.equal(request.tools,undefined)
    assert.equal(request.messages.length,1)
    const text = request.messages[0].content
    assert.equal(text.split(question).length,2)
    assert.match(text,/append_file.*已成功.*已追加/)
    assert.ok(!text.includes('仅本机片段-8624'))
    assert.ok(!text.includes(file) && !text.includes(marker.trim()))
  }
  assert.equal(await readFile(file,'utf8'),marker)
  console.log('PASS summary after restart used only reviewed output, preserved the trace and unrelated draft')
  await click('send')
  await wait('!'+el('stop')+'.hidden')
  await until('follow-up delivered',()=>requests.length===5)
  assert.ok(!JSON.stringify(requests[4]).includes('仅本机片段-8624'))
  await click('model-picker')
  await wait('document.querySelector(".picker button[title=another]")')
  await ui('document.querySelector(".picker button[title=another]").click()')
  await wait(el('confirm-model-change'))
  assert.equal(await ui(el('stop')+'.hidden'),false)
  await click('confirm-model-change')
  await wait(el('stop')+'.hidden && '+el('model-picker')+'.innerText.includes("another")')
  console.log('PASS model picker also confirms interruption before switching')
  await close()
} catch(error) {
  // Capture state without transmitting request bodies, credentials or paths.
  if(chat&&!chat.closed){
    const view=await ui(`({
      answer:[...document.querySelectorAll('.answer')].map(e=>[e.textContent.length,e.textContent.includes('上一次追加已成功')]),
      stopped:document.querySelector('[data-role=stop]')?.hidden,
      recovery:!!document.querySelector('[data-role=recover-tools]'),
      pending:!!document.querySelector('.ai-review')
    })`).catch(()=>null)
    console.error('Recovery state',{requests:requests.length,view})
  }
  throw error
} finally {
  summaryGate.resolve()
  server.close()
  server.closeAllConnections()
  if (app) await app.close()
  await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:200})
}
