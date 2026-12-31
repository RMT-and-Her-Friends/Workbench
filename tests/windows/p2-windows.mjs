// Real local stdio plugin, native trigger scheduler and WebView importer.
// The only runnable steps are a constant return and short waits.
import {macroWorkspace,enableMacroPlugin,setMacroPolicy,checkTriggerSummary} from '../helpers/macro-policy.mjs'
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {cp,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,policySource,root,setValue,sleep,trustFixtureMacro} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-p2-'))
const library=path.join(createMacroStore(home),'library.json')
const target=path.join(home,'本地测试.txt')
const item={kind:'macro',id:'event',parent:null,name:'收到事件',steps:[{kind:'return',id:'ret',value:42}]}
const role=name=>'[data-role="'+name+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const row='[data-macro-id=event]'
const state=value=>wait(el(row)+'?.dataset.triggerState==='+JSON.stringify(value))
const book=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
let page,app
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function click(selector) {
  const t=el(selector)
  await wait(t+'?.getClientRects().length && !'+t+'.disabled && !'+t+'.closest("[inert]")')
  await ui(t+'.click();true')
}
async function start(initial=false){
  app=await launch({home,port})
  if(initial)await enableMacroPlugin(app,'file-events','file_updated')
  page=await macroWorkspace(app)
  await trustFixtureMacro(ui,item.id)
  await ui("import('./protocol.js').then(({runtimeEvents})=>{window.done=[];runtimeEvents.addEventListener('macro.done',({detail})=>done.push(detail))})")
  await wait('!!'+el(row))
}
async function saveRule(){
  await click(role('trigger-save'))
  await wait('!document.querySelector("#macro-triggers[open]")')
}
async function checkEvents(){
  await setMacroPolicy(app,page,'file-events','file_updated','prompt')
  await click(row)
  await click(role('macro-triggers'))
  await click(role('trigger-add-event'))
  assert.equal(await ui(el('[data-param=cursor]')),null)
  assert.equal(await ui(el(role('trigger-edge'))),null)
  assert.equal(await ui(el(role('trigger-interval-ms'))+'.value'),'1000')
  await setValue(page,role('trigger-interval-ms'),'500')
  await setValue(page,'#macro-triggers [data-param=file]',target)
  await checkTriggerSummary(page,[['file-events / file_updated','要求逐次询问，无法自动化']])
  await saveRule()
  await wait(el(row)+'?.dataset.triggerState && '+el(row)+'.dataset.triggerState!=="pending"')
  assert.equal(await ui(el(row)+'.dataset.triggerState'),'error',await ui(el(row)+'.title'))
  assert.equal(await ui('done.length'),0)
  assert.match(await ui(el(row)+'.title'),/逐次询问/)
  await setMacroPolicy(app,page,'file-events','file_updated','approve')
  await click(role('macro-triggers'))
  await checkTriggerSummary(page,[['file-events / file_updated','可用']])
  await saveRule()
  await state('ready')
  const [trigger]=(await book())[0].triggers
  assert.equal(trigger.kind,'event')
  assert.deepEqual(trigger.node.args,{file:target})
  assert.ok(!Object.hasOwn(trigger,'edge'))
  const event=await app.main.eval(`import('./protocol.js').then(async({request})=>
    (await request('tools.catalog')).tools.find(t=>t.plugin==='file-events'&&t.rawName==='file_updated'))`)
  assert.ok(!event.policyScopes.includes(await policySource(app.main,'macro','interactive')))
  assert.ok(!await ui('!!'+el('[data-macro-tool="'+event.name+'"]')))
  await writeFile(target,'created')
  await wait('done.length===1')
  assert.equal(await ui('done[0].returnValue'),'42')
  await sleep(1100)
  assert.equal(await ui('done.length'),1)
  await writeFile(target,'updated file')
  await wait('done.length===2')
  await click(role('macro-pause'))
  await state('paused')
  await writeFile(target,'while paused')
  await click(role('macro-resume'))
  await state('ready')
  await sleep(850)
  assert.equal(await ui('done.length'),2)
  await writeFile(target,'fresh')
  await wait('done.length===3')
  console.log('PASS explicit plugin authorization, cursor isolation, new events, no repeats or paused backlog')
}

async function checkBusyEvents(){
  await click(row)
  const before=await ui('done.length')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.holds=[]
    window.rebases=0
    runtimeEvents.addEventListener('macro.step',({detail:{id,nodeId,step}})=>{
      if(nodeId==='hold'&&step.state==='running')holds.push(id)
    })
    runtimeEvents.addEventListener('macro.triggers',({detail})=>{
      if(detail.pending.length)rebases++
    })
  })`)
  await writeFile(target,'start a short run')
  await wait('holds.length===1')
  await writeFile(target,'changed while the triggered macro was busy')
  await wait('done.length==='+ (before+1))
  assert.equal(await ui('done.at(-1).returnValue'),'42')
  await sleep(2300)
  assert.equal(await ui('holds.length'),1,'busy event replayed on the next poll')
  await click(role('macro-run'))
  await wait('holds.length===2')
  await writeFile(target,'changed during manual run')
  await wait('done.length==='+ (before+2)+'&&rebases===2')
  await state('ready')
  // A fresh change right after rearming must survive the next regular poll.
  await writeFile(target,'fresh change after rearming')
  await wait('done.length==='+ (before+3))
  assert.equal(await ui('holds.length'),3)
  assert.equal(await ui('done.at(-1).returnValue'),'42')
  console.log('PASS no busy replay between polls, immediate rearming and fresh idle event')
}

function archive(entries){
  const header=Buffer.alloc(16)
  header.write('RMPK')
  header.writeUInt32LE(entries.length,4)
  header.writeUInt32LE(0x524d434e,8)
  header.writeUInt32LE(1,12)
  const parts=[header]
  for(const [name,text] of entries){
    const filename=Buffer.from(name+'\0'),data=Buffer.from(text)
    const n=Buffer.alloc(4),size=Buffer.alloc(8)
    n.writeUInt32LE(filename.length)
    size.writeBigUInt64LE(BigInt(data.length))
    parts.push(n,filename,size,data)
  }
  return Buffer.concat(parts)
}
async function choose(name,content){
  const input=el(role('macro-bundle'))
  const data=JSON.stringify(Buffer.from(content).toString('base64'))
  await ui('(()=>{const f=new File([Uint8Array.from(atob('+data+'),s=>s.charCodeAt(0))],'+JSON.stringify(name)+');const t=new DataTransfer();t.items.add(f);'+input+'.files=t.files;'+input+'.dispatchEvent(new Event("change"));return true})()')
}
async function checkImport(){
  const source=[
    '[[table]]','id="Normal"','name="宏"','[Normal]','ModuleOrder=["Module1"]',
    '["Normal.Module1"]','Remark="测试模块"','MacroOrder=["Macro1","Macro2","Macro3","Macro4"]',
    '["Normal.Module1.Macro1"]','Remark="等待"','Macro="间隔7"','TK="^k"','TriggerSource="Keyboard"','TriggerType="1"',
    '["Normal.Module1.Macro2"]','Remark="缺失"','Macro="间隔_20,不认识_示例"',
    '["Normal.Module1.Macro3"]','Remark="重复"','Macro="间隔_1"','LoopCount="2"',
    '["Normal.Module1.Macro4"]','Remark="调用"','Macro="宏操作1"'
  ].join('\n')
  const entry=(key,data)=>JSON.stringify(key)+'='+JSON.stringify(JSON.stringify(data))
  const settings=(key,data)=>'[UserSettings]\n'+entry(key,data)
  const raw=archive([['MacroFile.toml',source],
    ['IntervalFile.toml',settings('间隔7',{Type:'固定',Time1:35})],
    ['SubMacroFile.toml',settings('宏操作1',{Serial:'Normal.Module1.Macro1',InsertCount:1,CallType:'插入到当前宏'})]])
  const before=await book()
  await choose('MacroFile.toml',source)
  await wait('!!'+el(role('legacy-select')))
  await click(role('action-cancel'))
  assert.deepEqual(await book(),before)
  await choose('演示.rmt',raw)
  await wait('!!'+el(role('legacy-select')))
  await click(role('legacy-none'))
  assert.ok(await ui(el(role('action-confirm'))+'.disabled'))
  await click('.ma-legacy section:last-child input')
  assert.ok(await ui(el(role('legacy-select'))+'.indeterminate'))
  assert.equal(await ui(el(role('action-confirm'))+'.textContent'),'导入 2 个宏')
  await click(role('legacy-all'))
  assert.equal(await ui('document.querySelectorAll(".ma-legacy section label .ma-warning").length'),1)
  await click('.ma-legacy section:last-child summary')
  await wait(el('.ma-legacy section:last-child details')+'.textContent.includes("测试模块 / 等待")')
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const saved=await book()
  assert.deepEqual(saved.slice(0,before.length),before)
  const added=saved.slice(before.length)
  const macros=added.filter(i=>i.kind==='macro')
  assert.equal(macros.length,4)
  assert.equal(added[0].name,'旧版 · 演示')
  const [first,review,repeat,call]=macros
  assert.equal(first.steps[0].rawName,'wait')
  assert.deepEqual(first.steps[0].args,{milliseconds:35})
  assert.equal(first.triggers[0].key,'Ctrl+K')
  assert.equal(first.triggers[0].enabled,false)
  assert.ok(review.steps[0].disabled&&review.steps[0].kind==='group')
  assert.equal(repeat.steps[0].rawName,'repeat_count')
  assert.equal(call.steps[0].macroId,first.id)
  assert.equal(await ui('done.length'),0)
  for(const macro of [first,repeat,call]){
    await click('[data-macro-id="'+macro.id+'"]')
    await click(role('macro-run'))
    await wait(el(role('macro-status'))+'.dataset.state==="success"')
  }
  assert.equal(await ui('done.length'),3)
  console.log('PASS preview and cancel, RMPK sidecars, no overwrite or auto-run, disabled hotkeys and partial macros, converted wait, loop and child call')

  const shared=params=>ui("import('./protocol.js').then(({request})=>request('macro.shared',"+JSON.stringify(params)+"))")
  const duplicate=source.replace('["Module1"]','["Module1","Module2"]')+
    '\n[Normal.Module2]\nRemark="测试模块"\nMacroOrder=["Macro5"]\n[Normal.Module2.Macro5]\nRemark="删除"\nMacro="变量1"'
  await shared({op:'set',name:'count',value:7})
  await choose('重名.rmt',archive([['MacroFile.toml',duplicate],
    ['VariableFile.toml',settings('变量1',{ToggleArr:[1],VariableArr:['count'],OperaTypeArr:['删除']})]]))
  const share=role('legacy-share'),last='.ma-legacy section:last-child'
  await wait('!!'+el(share))
  assert.equal(await ui(el(share)+'.checked'),false)
  assert.match(await ui(el(last)+'.textContent'),/测试模块 2 \/ 删除/)
  await click(last+' summary')
  const details=el(last+' details')
  await wait(details+'.textContent.includes("共享.count_导入")')
  await click(share)
  assert.ok(!await ui(details+'.textContent.includes("count_导入")'))
  await click(share)
  await shared({op:'set',name:'count_导入',value:8})
  await click(role('action-confirm'))
  await wait(details+'.textContent.includes("共享.count_导入2")')
  assert.deepEqual(await book(),saved)
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const imported=(await book()).slice(saved.length)
  const del=imported.find(m=>m.name==='删除')
  assert.equal(del.steps.find(s=>s.op==='delete').name,'count_导入2')
  assert.equal(imported.find(m=>m.id===del.parent).name,'测试模块 2')
  assert.deepEqual((await shared({op:'list'})).variables,{count:'7',count_导入:'8'})
  assert.equal(await ui('done.length'),3)
  console.log('PASS duplicate module titles and rechecked shared delete preview without executing imported steps')

  const graph=[
    '[[table]]','id="Normal"','name="宏"','[Normal]','ModuleOrder=["Module1"]',
    '["Normal.Module1"]','Remark="图形模块"','MacroOrder=["Macro1"]',
    '["Normal.Module1.Macro1"]','Remark="图形等待"','Macro="图形开始节点1"',
    'TK="F8"','TriggerSource="Keyboard"','TriggerType="5"','HoldTime="620"'
  ].join('\n')
  const nodes=settings('图形节点1',{CurCMD:'间隔_17',NextNodeArr:['图形节点2']})+'\n'+
    entry('图形节点2',{CurCMD:'间隔_22',NextNodeArr:[]})
  await choose('图形.rmt',archive([['MacroFile.toml',graph],
    ['GraphStartNodeFile.toml',settings('图形开始节点1',{NodeArr:['图形节点1']})],
    ['GraphNodeFile.toml',nodes]]))
  await wait('!!'+el(role('legacy-select')))
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const converted=(await book()).find(m=>m.name==='图形等待')
  const [group]=converted.steps
  assert.equal(group.kind,'group')
  assert.ok(!group.disabled)
  assert.deepEqual(group.body.map(s=>[s.rawName,s.args.milliseconds]),[['wait',17],['wait',22]])
  const [hotkey]=converted.triggers
  assert.deepEqual([hotkey.key,hotkey.mode,hotkey.thresholdMs,hotkey.enabled],['F8','longPress',620,false])
  assert.equal(await ui('done.length'),3)
  console.log('PASS RMPK graph sidecars, ordered steps and disabled long press after import')
}

try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items:[item]}))
  await cp(path.join(root,'packs','examples','file-events'),path.join(home,'plugins','file-events'),{recursive:true})
  await start(true)
  await checkEvents()
  assert.ok(await app.close())
  app=undefined
  const items=await book()
  items[0].triggers[0].intervalMs=2000
  items[0].steps.unshift({kind:'tool',id:'hold',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:650}})
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items}))
  await start()
  await click(row)
  await state('ready')
  await sleep(800)
  assert.equal(await ui('done.length'),0)
  console.log('PASS restart establishes a fresh baseline')
  await checkImport()
  await checkBusyEvents()
  assert.ok(await app.close())
  app=undefined
} catch(error){
  if(app&&page)console.error(await ui(el(row)+'.title').catch(()=>''))
  if(app&&page)console.error(await ui('Array.from(document.querySelectorAll("#macro-pop[open],#macro-triggers[open],.mt-error,[data-role=macro-status]"),e=>e.textContent.slice(0,260))').catch(()=>[]))
  throw error
} finally {
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:100})
}
