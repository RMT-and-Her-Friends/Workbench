// A disposable profile. Shortcut configuration uses an unmatched foreground
// selector, so even this test's chosen key is never registered globally.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,setValue,until,macroModule} from '../helpers/windows.mjs'
import {localStamp} from '../../packs/macro/calendar.js'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-phase2-'))
const file=path.join(createMacroStore(home),'library.json')
const count=name=>({id:'inc',kind:'variable',scope:'shared',name,op:'add',value:1})
const starter={id:'boot',kind:'macro',name:'开机',steps:[
  {id:'wait',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:1450}},count('开机')]}
const timer={id:'timer',kind:'macro',name:'周期',steps:[count('周期')]}
const role=name=>'[data-role="trigger-'+name+'"]'
const macro=name=>'[data-role="macro-'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const book=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const field=(name,value)=>setValue(app.main,role(name),value)
const request=(method,params)=>ui("import('./protocol.js').then(({request})=>request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
const shared=async name=>(await request('macro.shared',{op:'list'})).variables[name]
async function click(s){
  const node=el(s)
  await wait(node+'?.getClientRects().length && !'+node+'.disabled && !'+node+'.closest("[inert]")')
  await ui(node+'.click();true')
}
async function save(){
  await click(role('save'))
  await wait('!document.querySelector("#macro-triggers[open]")')
}
async function recordingChoices(){
  // Exercise the real editor with synthetic rows. Never start input capture.
  const rows=['notes.exe','reader.exe','NOTES.EXE'].map((process,i)=>({
    window_id:'test-'+i,title:'文档',class:'Edit',process
  }))
  const record=name=>'[data-role="record-'+name+'"]'
  const target=el(record('window'))
  await ui(`${macroModule('record.js')}.then(({recordMacro})=>recordMacro({
    name:'窗口范围',steps:[],stopPicker(){},windows:async()=>${JSON.stringify(rows)}
  }))`)
  await click(record('refresh'))
  await wait(target+'.options.length===5')
  assert.deepEqual(await ui('Array.from('+target+'.options,o=>[o.value,o.disabled])'),[
    ['foreground',false],['desktop',false],['test-0',true],['test-1',false],['test-2',true]
  ])
  await setValue(app.main,record('window'),'test-1')
  assert.equal(await ui(el(record('binding-process'))+'.value'),'reader.exe')
  await setValue(app.main,record('binding-mode'),'titleContains')
  await setValue(app.main,record('binding'),'文')
  assert.equal(await ui(el(record('start'))+'.disabled'),false)
  await setValue(app.main,record('window'),'desktop')
  assert.equal(await ui(el(record('binding'))),null)
  await click(record('discard'))
  console.log('PASS recording scope editor, duplicate window criteria and switching back to desktop')
}
try{
  await mkdir(path.dirname(file))
  await writeFile(file,JSON.stringify({version:1,items:[starter,timer]}))
  app=await launch({home,port})
  await click(row('boot'))
  await recordingChoices()
  await click(macro('triggers'))
  await click(role('add-startup'))
  await field('macro-limit','1')
  await field('limit','0')
  await click(role('add-startup'))
  await click(role('save'))
  await wait(el('.mt-card .mt-error')+'.textContent.includes("一条")')
  await click('.mt-card:last-child '+role('delete'))
  await click(role('add-hotkey'))
  await field('key','F15')
  await field('mode','longPress')
  await field('threshold','600')
  await click(role('scoped'))
  await click(role('save'))
  await wait(el('.mt-card:last-child .mt-error')+'.textContent.includes("窗口")')
  await field('window-process','rmt-absent-test.exe')
  await field('window-mode','titleContains')
  await field('window','编辑')
  await save()
  const [first]=await book()
  assert.equal(first.maxRunSeconds,1)
  assert.equal(first.triggers[0].maxRunSeconds,0)
  const key=first.triggers[1]
  assert.deepEqual(key.window,{process:'rmt-absent-test.exe',titleContains:'编辑'})
  assert.equal(key.thresholdMs,600)
  for(const mode of ['release','doublePress','hold','toggle']){
    await click(macro('triggers'))
    assert.equal(await ui(el(role('window-process'))+'.value'),'rmt-absent-test.exe')
    await field('mode',mode)
    await save()
    assert.equal((await book())[0].triggers[1].mode,mode)
    assert.equal((await book())[0].triggers[1].thresholdMs,undefined)
  }
  assert.equal(await shared('开机'),undefined)
  console.log('PASS shortcut modes and scoped editor, duplicate startup rejection and per-trigger duration')
  await app.close()
  app=await launch({home,port})
  await until('startup override permits wait beyond macro limit',async()=>await shared('开机')==='1')
  const {revision}=await request('macro.open')
  await request('macro.ready',{revision})
  await click(row('boot'))
  await click(macro('pause'))
  await click(macro('resume'))
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>window.lastResult=detail))")
  await click(macro('run'))
  const result=await wait('window.lastResult')
  assert.match(result.error,/超时/)
  assert.equal(result.timedOut,true)
  assert.equal(result.cancelled,false)
  assert.equal(await shared('开机'),'1')
  console.log('PASS startup once, no replay on reopen or resume, manual wall-clock limit')

  await click(row('timer'))
  await click(macro('triggers'))
  await click(role('add-interval'))
  await field('seconds','2')
  await click(role('anchored'))
  const start=Math.ceil(Date.now()/1000)*1000+3000
  await field('start-at',localStamp(start))
  await field('end-at',localStamp(start-1000))
  await click(role('save'))
  await wait(el('.mt-card .mt-error')+'.textContent.includes("结束时间")')
  await field('end-at',localStamp(start))
  // Lose the actual write reply and refuse any legacy launch tickets.
  await ui(`(()=>{
    const receive=window.rmtReceive
    window.nativeRuns=[]
    window.legacyOffers=0
    window.lostWrite=false
    window.rmtReceive=m=>{
      if(m.event==='services.event.macro.trigger'){window.legacyOffers++;return}
      if(m.event==='services.event.macro.started')window.nativeRuns.push(m.data.macroId)
      if(!window.lostWrite && m.value?.revision && m.value?.triggers){
        window.lostWrite=true
        return receive({...m,error:{code:'writeUnknown'}})
      }
      return receive(m)
    }
    return true
  })()`)
  await save()
  assert.equal(await ui('window.lostWrite'),true)
  assert.equal((await book())[1].triggers[0].startAt,start)
  await until('aligned first trigger',async()=>await shared('周期')==='1')
  assert.deepEqual(await ui('window.nativeRuns'),['timer'])
  assert.equal(await ui('window.legacyOffers'),0)
  console.log('PASS lost write receipt recovered and native trigger ran without UI launch')
  await wait(el(macro('triggers'))+'.dataset.triggerState==="expired"')
  assert.equal(await shared('开机'),'1')
  console.log('PASS anchored start, inclusive end, expiration and independent runs')
}catch(e){
  if(app)console.error(await ui('Array.from(document.querySelectorAll(".mt-error,.toast,[data-role=macro-status]"),el=>el.textContent)').catch(()=>null))
  throw e
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-phase2-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
