// Disposable WebView2 library. No macros are launched.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {mkdir,mkdtemp,readFile,rm,unlink,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import {launch,reviewShot,root} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.join(root,'target')
const home=await mkdtemp(path.join(temp,'rmt-versions-'))
const library=path.join(createMacroStore(home),'library.json')
const versions=path.join(path.dirname(library),'versions')
const call=id=>({kind:'call',id:'invoke',macroId:id,args:{}})
const timer=id=>[{kind:'interval',id,seconds:86400,enabled:true}]
const output=(directory,password)=>({kind:'group',id:'publish',title:'保存',body:[
  {kind:'variable',id:'folder',scope:'local',name:'输出目录',op:'set',value:directory},
  {kind:'variable',id:'password',scope:'local',name:'密码',op:'set',value:password},
]})
const historical={version:1,items:[
  {kind:'macro',id:'main',name:'原流程',steps:[output('D:\\旧版','private-before'),call('child')],triggers:timer('old')},
  {kind:'macro',id:'child',name:'整理结果',steps:[
    ...Array.from({length:50},(_,i)=>({kind:'comment',id:'note'+i,note:'private-line-'+i})),
    {kind:'return',id:'return',value:5},
  ]},
]}
const current={version:1,items:[
  {kind:'folder',id:'f',name:'新文件夹'},
  {kind:'macro',id:'main',parent:'f',name:'当前流程',steps:[output('D:\\新版','private-now'),{kind:'comment',id:'temp',note:'private-note'}]},
  {kind:'macro',id:'timer',name:'自动检查',steps:[call('manual')],triggers:timer('check')},
  {kind:'macro',id:'new',name:'后续编辑',steps:[{kind:'comment',id:'note',note:'保留'}]},
  {kind:'macro',id:'manual',parent:'f',name:'手动整理',steps:[call('main')]},
]}
const role=name=>'[data-role="macro-'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const row=id=>'[data-macro-id="'+id+'"]'
const disk=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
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
  assert.match(summary,/找回 1 项，修改 1 项，移除 4 项/)
  assert.match(summary,/整库恢复将移除 · 后续编辑/)
  const diff='.mc-versions details[data-item=main]'
  await wait(el(diff+' .mv-field')+'?.getClientRects().length')
  const details=await ui(el(diff)+'.innerText')
  assert.match(details,/第 1\.A1 步 · 变量操作 · 输出目录/)
  assert.match(details,/D:\\新版[\s\S]*D:\\旧版/)
  assert.match(details,/新增 · 第 2 步/)
  assert.match(details,/删除 · 第 2 步/)
  assert.match(details,/新文件夹 \/ 手动整理.*直接调用/)
  assert.match(details,/自动检查.*间接调用/)
  assert.doesNotMatch(await ui(el('.mc-versions')+'.outerHTML'),/private-/)
  await reviewShot(app,'13-version')
  const reveal=diff+' '+role('version-reveal')
  await click(reveal)
  assert.match(await ui(el(diff)+'.textContent'),/private-now.*private-before/)
  assert.doesNotMatch(await ui(el(diff)+'.textContent'),/private-note/)
  await click(reveal)
  assert.doesNotMatch(await ui(el(diff)+'.outerHTML'),/private-/)
  const child='.mc-versions details[data-item=child]'
  const count=()=>ui(el(child)+'.querySelectorAll(".mv-step").length')
  await click(child+' summary')
  await wait(el(child+' '+role('version-more'))+'?.getClientRects().length')
  assert.equal(await count(),50)
  await click(child+' '+role('version-more'))
  assert.equal(await count(),51)
  assert.doesNotMatch(await ui(el(child)+'.outerHTML'),/private-line-/)
  await click(child+' '+role('version-reveal'))
  assert.match(await ui(el(child)+'.textContent'),/private-line-/)
  await click(child+' summary')
  await wait('!'+el(child+' .mv-step'))
  assert.doesNotMatch(await ui(el(child)+'.outerHTML'),/private-line-/)
  console.log('PASS 51-step version paginates and discards revealed values on collapse')
  assert.deepEqual(await disk(),current)
  console.log('PASS nested current-to-restored paths, added/deleted steps, private values and indirect callers')
  await click(role('rollback-item')+'[data-item=main]')
  await wait(el(role('restore-ok'))+'?.getClientRects().length')
  const message=await ui(el('#action p')+'.textContent')
  assert.match(message,/找回缺失的子宏「整理结果」/)
  assert.match(message,/受影响的调用方有「手动整理」、「自动检查」/)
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
  await unlink(macroFile(home,'library.json'))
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
