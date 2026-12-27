// Disposable WebView2 library. No macros are launched.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {mkdir,mkdtemp,readFile,rm,unlink,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import {launch,root} from './windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.join(root,'target')
const home=await mkdtemp(path.join(temp,'rmt-versions-'))
const library=path.join(home,'macros','library.json')
const versions=path.join(home,'macros','versions')
const call=id=>({kind:'call',id:'invoke',macroId:id,args:{}})
const timer=id=>[{kind:'interval',id,seconds:86400,enabled:true}]
const historical={version:1,items:[
  {kind:'macro',id:'main',name:'原流程',steps:[call('child')],triggers:timer('old')},
  {kind:'macro',id:'child',name:'整理结果',steps:[{kind:'return',id:'return',value:5}]},
]}
const current={version:1,items:[
  {kind:'folder',id:'f',name:'新文件夹'},
  {kind:'macro',id:'main',parent:'f',name:'当前流程',steps:[]},
  {kind:'macro',id:'timer',name:'自动检查',steps:[call('main')],triggers:timer('check')},
  {kind:'macro',id:'new',name:'后续编辑',steps:[{kind:'comment',id:'note',note:'保留'}]},
]}
const role=name=>'[data-role="macro-'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const row=id=>'[data-macro-id="'+id+'"]'
const disk=async()=>JSON.parse(await readFile(library,'utf8'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const b=el(selector)
  await wait(b+'?.getClientRects().length && !'+b+'.disabled && !'+b+'.closest("[inert]")')
  await ui(b+'.click();true')
}
async function preview(){
  await click(role('versions'))
  await click(role('version')+'[data-reason=bulk]')
  await wait(el(role('recover-all'))+'?.getClientRects().length')
  return ui(el('.mc-versions')+'.textContent')
}
try{
  await mkdir(versions,{recursive:true})
  const bytes=JSON.stringify(historical)
  const digest=createHash('sha256').update(bytes).digest('hex')
  const file=(BigInt(Date.now())*1000000n).toString(16)+'-1-0-bulk-'+digest+'.json'
  await writeFile(path.join(versions,file),bytes)
  await writeFile(library,JSON.stringify(current))
  app=await launch({home,port})
  const summary=await preview()
  assert.match(summary,/找回 1 项，修改 1 项，移除 3 项/)
  assert.match(summary,/整库恢复将移除 · 后续编辑/)
  await click(role('rollback-item')+'[data-item=main]')
  await wait(el(role('restore-ok'))+'?.getClientRects().length')
  const message=await ui(el('#action p')+'.textContent')
  assert.match(message,/找回缺失的子宏「整理结果」/)
  assert.match(message,/停用调用方「自动检查」的触发器/)
  assert.deepEqual(await disk(),current)
  await click(role('restore-ok'))
  await wait(el(row('main'))+'?.ariaCurrent==="true" && '+el(row('child'))+'?.getClientRects().length')
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(row('main'))+').length'),1)
  const expected=structuredClone(current)
  expected.items[1]={...structuredClone(historical.items[0]),parent:'f'}
  expected.items[1].triggers[0].enabled=false
  expected.items[2].triggers[0].enabled=false
  expected.items.push(historical.items[1])
  assert.deepEqual(await disk(),expected)
  // The in-memory copy must match disk even on a later full-library save.
  await click(role('new'))
  await wait(el(role('save'))+'.textContent.includes("已保存")')
  const after=await disk()
  assert.equal(after.items.length,expected.items.length+1)
  for(const item of expected.items)assert.deepEqual(after.items.find(i=>i.id===item.id),item)
  console.log('PASS preview removals, rollback one macro, recover dependencies and stop automatic callers')

  await app.close()
  app=undefined
  await unlink(library)
  app=await launch({home,port})
  await preview()
  await click(role('recover-all'))
  await click(role('restore-ok'))
  await wait(el(row('child'))+'?.getClientRects().length')
  const restored=structuredClone(historical)
  restored.items[0].triggers[0].enabled=false
  assert.deepEqual(await disk(),restored)
  console.log('PASS restore a missing library with timers disabled')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),temp)
    assert.ok(path.basename(home).startsWith('rmt-versions-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
