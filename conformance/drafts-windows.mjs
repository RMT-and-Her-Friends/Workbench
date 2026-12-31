// Use real process restarts, separate WebView profiles and a loopback model.
import {aiFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from './windows.mjs'

const temp = await mkdtemp(path.join(os.tmpdir(),'rmt-drafts-'))
const home = path.join(temp,'profile'), port = 9419
const chats = path.join(home,'ai','chats')
const first = '草稿甲\n  仅本机保留 🥕', second = '草稿乙，发送给本地模型', followUp = '会话里的未发送追问'
const requests = []
const server = createServer(async (req,res) => {
  res.writeHead(200,{'Content-Type':'application/json'})
  if (req.method === 'GET') return res.end(JSON.stringify({data:[{id:'fixture'}]}))
  const parts = []
  for await (const part of req) parts.push(part)
  requests.push(JSON.parse(Buffer.concat(parts)))
  res.end(JSON.stringify({id:'test',object:'chat.completion',model:'fixture',
    choices:[{index:0,message:{role:'assistant',content:'收到草稿乙'},finish_reason:'stop'}]}))
})
let app,chat
async function start(profile = home) {
  assert.equal((await getTargets(port)).length,0)
  app = await launch({home:profile,port})
  chat = await app.main.workspace('rmt-chat')
  await wait(el('composer')+'?.disabled===false')
}
async function close(viaButton=false) {
  if(viaButton){
    const unavailable=await app.main.eval(`import('./protocol.js').then(async ({request})=>
      (await request('journal.list',{source:'app'})).items.some(item=>item.message.includes('系统托盘不可用')))`)
    assert.ok(unavailable,'This check requires a desktop without a working notification icon')
    await app.main.wait('document.querySelector(".window-close").title==="关闭"')
    await app.main.eval('document.querySelector(".window-close").click();true')
  }
  assert.equal((await app.close(!viaButton))?.code,0)
  app = null
}
const el = role => 'document.querySelector("[data-role='+role+']")'
const all = role => '[...document.querySelectorAll("[data-role='+role+']")]'
const ui = expr => chat.eval(expr)
const wait = expr => chat.wait(expr)
const fill = text => setValue(chat,'[data-role=composer]',text)
const value = () => ui(el('composer')+'.value')
const count = () => ui(all('draft-item')+'.length')
const draft = title => all('draft-item')+'.find(b=>b.title.includes('+JSON.stringify(title)+'))'
async function click(role) {
  const selector = el(role)
  await wait(selector+'?.getClientRects().length && !'+selector+'.disabled')
  await ui(selector+'.click()')
}
async function select(title,expected) {
  const selector = draft(title)
  await wait(selector+'?.getClientRects().length')
  await ui(selector+'.click()')
  assert.equal(await value(),expected)
}
try {
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  // Local drafts can be closed before the history service even opens the directory.
  // Start it empty and assert no conversation was created before the first send.
  await mkdir(chats,{recursive:true})
  await writeFile(path.join(home,'ai','settings.json'),JSON.stringify({
    base:'http://127.0.0.1:'+server.address().port+'/v1',model:'fixture',protectedKey:''
  }))
  await start()
  await click('tool-toggle')
  await wait('document.querySelector("#tool-menu:popover-open input[data-tool=calculate]")?.getClientRects().length')
  await ui('document.querySelector("input[data-tool=calculate]").click()')
  await click('tool-done')
  assert.equal(await ui(el('tool-toggle')+'.ariaPressed'),'true')
  await fill(first)
  await click('new-chat')
  assert.equal(await value(),'')
  assert.equal(await ui(el('tool-toggle')+'.ariaPressed'),'false')
  await fill(second)
  await select('草稿甲',first)
  assert.equal(await ui(el('tool-toggle')+'.ariaPressed'),'true')
  await select('草稿乙',second)
  assert.equal(await count(),2)
  assert.equal(await ui(all('chat-item')+'.length'),0)
  await close(process.argv.includes('--close-without-tray'))
  if(process.argv.includes('--close-without-tray'))console.log('PASS unavailable tray falls back to graceful close with pending drafts')
  assert.deepEqual(await readdir(aiFile(home,'chats')),[])
  assert.equal(requests.length,0)
  await start(path.join(temp,'unrelated'))
  assert.equal(await count(),0)
  assert.equal(await value(),'')
  await close()
  await start()
  assert.equal(await count(),2)
  await select('草稿甲',first)
  assert.equal(await ui(el('tool-toggle')+'.ariaPressed'),'false')
  await select('草稿乙',second)
  console.log('PASS two unsent drafts survive a restart, remain profile-local and never restore tool grants')
  // 仅丢掉本次清除已发草稿的本地操作，保留真实接纳记录以验证重启核对。
  await ui(`(()=>{
    const db=globalThis.workspaceStorage,remove=db.removeItem
    db.removeItem=key=>{
      const raw=db.getItem(key)
      if(raw&&JSON.parse(raw).submission){
        globalThis.pendingReceipt=JSON.parse(raw).submission
        db.removeItem=remove
        return
      }
      return remove(key)
    }
    return true
  })()`)
  await click('send')
  await wait('document.querySelector(".answer")?.textContent.includes("收到草稿乙") && '+el('stop')+'.hidden')
  assert.equal(await count(),1)
  assert.equal(await value(),'')
  assert.equal(requests.length,1)
  const pending=await ui('globalThis.pendingReceipt')
  assert.match(pending.provider,/^rmt-ai-service@[a-f0-9]{64}$/)
  assert.equal(requests[0].messages.at(-1).content,second)
  assert.ok(!JSON.stringify(requests).includes('草稿甲'))
  await fill(followUp)
  await close()
  const files = (await readdir(aiFile(home,'chats'))).filter(file => file.endsWith('.json'))
  assert.equal(files.length,1)
  const saved = await readFile(aiFile(home,'chats',files[0]),'utf8')
  assert.ok(!saved.includes('草稿甲') && !saved.includes(followUp))
  await start()
  assert.equal(await count(),1)
  assert.equal(requests.length,1)
  console.log('服务接纳后丢失草稿清除操作，重启按原提交核对，只清除已发版本')
  await click('chat-item')
  await wait(el('composer')+'.value==='+JSON.stringify(followUp))
  await select('草稿甲',first)
  await click('delete-draft')
  await click('confirm-delete-draft')
  assert.equal(await value(),'')
  assert.equal(await count(),0)
  await click('chat-item')
  assert.equal(await value(),followUp)
  await close()
  await start()
  assert.equal(await count(),0)
  await click('chat-item')
  await wait(el('composer')+'.value==='+JSON.stringify(followUp))
  assert.equal(requests.length,1)
  console.log('PASS sending and deleting consume only the selected draft, chat follow-ups restore separately')
  const alternate='另一窗口的追问'
  await ui(`(async()=>{
    const key='ai.drafts.v1.chat.'+${JSON.stringify(files[0].slice(0,-5))}+'.'+crypto.randomUUID()
    await globalThis.workspaceStorage.setItem(key,JSON.stringify({text:${JSON.stringify(alternate)},updated:Date.now(),version:1}))
    return true
  })()`)
  await close()
  await start()
  await wait(all('chat-draft')+'.length===2')
  for(const text of [followUp,alternate]){
    await ui(all('chat-draft')+'.find(b=>b.textContent.includes('+JSON.stringify(text)+')).click()')
    await wait(el('composer')+'.value==='+JSON.stringify(text))
  }
  await fill('改动另一份追问')
  await close()
  await start()
  await wait(all('chat-draft')+'.length===2')
  for(const text of [followUp,'改动另一份追问']){
    assert.ok(await ui(all('chat-draft')+'.some(b=>b.textContent.includes('+JSON.stringify(text)+'))'))
  }
  assert.equal(requests.length,1)
  console.log('同一对话两份草稿可分别选择，编辑一份并重启后另一份保留，没有额外模型请求')
  await close()
} finally {
  server.close()
  server.closeAllConnections()
  if (app) await app.close()
  await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:200})
}
