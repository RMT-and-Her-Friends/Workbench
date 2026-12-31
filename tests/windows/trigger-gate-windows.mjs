// Real WebView2 and native timers, isolated library. No tools or simulated input.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue,sleep} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-trigger-gate-'))
const library=path.join(createMacroStore(home),'library.json')
const items=['a','b'].map((id,index)=>({
  kind:'macro',id,name:'计时器 '+id,parent:null,
  triggers:[{kind:'interval',id:'timer-'+id,seconds:1,enabled:true}],
  steps:[{kind:'return',id:'value-'+id,value:index+1}]
}))
const dialog='#macro-triggers[open]'
const seconds=dialog+' [data-role=trigger-seconds]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function edit(id){
  await click('[data-macro-id='+id+']')
  await click('[data-role=macro-triggers]')
  await wait(el(seconds)+'?.value==="1"')
}
async function close(action){
  await click(dialog+' [data-role=trigger-'+action+']')
  await wait('!'+el(dialog))
}

// A second provider stalls restart long enough for the native one-second
// timer to become due. Only install it on the isolated approval desktop.
async function restartPeer(){
  const name='example-guard',folder=path.join(home,'plugins',name)
  await mkdir(folder,{recursive:true})
  await copyFile(path.join(root,'sdk/service.mjs'),path.join(folder,'service.mjs'))
  const doc=JSON.parse(await readFile(path.join(root,'packs/examples/service-provider/plugin.json')))
  doc.name=name
  const spec=doc.extensions['local.rmt.workbench'].runtimeService
  spec.background=true
  await writeFile(path.join(folder,'plugin.json'),JSON.stringify(doc))
  await writeFile(path.join(folder,'server.mjs'),`
    import {serve} from './service.mjs'
    import {setTimeout as delay} from 'node:timers/promises'
    await serve('echo',1,ctx=>{
      ctx.on('background',()=>true)
      ctx.on('idle',async()=>{await delay(1900);return false})
      ctx.register('say',()=>true)
    })
  `)
  const rpc=(method,params)=>app.main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params??{})+"))")
  const {stamp}=(await rpc('plugins.refresh')).plugins.find(p=>p.name===name)
  await rpc('plugins.setEnabled',{name,stamp,enabled:true})
  await app.main.wait("import('./protocol.js').then(m=>m.request('services.list')).then(list=>list.some(s=>s.name==='echo'&&s.background==='ready'))")
}

async function checkReservation(){
  const old=await app.main.eval('timers.done.b')
  await app.main.wait('timers.done.b>'+old)
  // Wait for the next scheduler tick to retire the just-completed run.
  await sleep(90)
  const before=await app.main.eval('timers.started')
  const result=await app.main.eval(`import('./protocol.js').then(async m=>{
    const started=performance.now()
    const reason=await m.request('updates.restart',{ticket:'fixture',confirmed:true}).then(()=>'',e=>e.detail)
    return {reason,elapsed:performance.now()-started}
  })`)
  assert.equal(result.reason,'仍有任务或服务正在运行，请结束相关操作后再重启。')
  assert.ok(result.elapsed>=1000,'the peer did not hold the restart')
  assert.deepEqual(await app.main.eval('timers.started'),before,'timer started during restart')
  await app.main.wait('timers.done.b>'+before.b)
  assert.equal(await app.main.eval('timers.started.b'),before.b+1)
  console.log('PASS native timer skipped its due time during restart and resumed after a peer timeout')
}

try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  if(process.env.RMT_ARCHITECTURE_DESKTOP)await restartPeer()
  page=await app.main.workspace('rmt-macro')
  await wait(el('[data-macro-id=b]')+'?.getClientRects().length')
  await app.main.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.timers={started:{a:0,b:0},done:{a:0,b:0},errors:[]}
    const jobs=new Map()
    runtimeEvents.addEventListener('services.event.macro.started',({detail:{id,macroId}})=>{
      jobs.set(id,macroId)
      timers.started[macroId]++
    })
    runtimeEvents.addEventListener('services.event.macro.triggerError',({detail})=>timers.errors.push(detail))
    runtimeEvents.addEventListener('services.event.macro.done',({detail})=>{
      const owner=jobs.get(detail.id)
      if(!owner)return
      jobs.delete(detail.id)
      if(!detail.returned||detail.returnValue!==(owner==='a'?'1':'2'))timers.errors.push(detail)
      else timers.done[owner]++
    })
  })`)
  // Only the two local return-only macros from this disposable fixture
  // are eligible for the reviewed automatic scope.
  await ui(`import('./protocol.js').then(async ({request})=>{
    const {revision,library}=await request('macro.open')
    if(library.items.length!==2||!library.items.every(m=>m.steps.length===1&&m.steps[0].kind==='return'))throw Error('Unexpected fixture')
    for(const {id:macroId} of library.items){
      const params={macroId,revision,op:'trust'}
      const {ticket}=await request('macro.permission',params)
      await request('macro.permission',{...params,ticket})
    }
  })`)
  await app.main.wait('timers.done.a && timers.done.b')
  if(process.env.RMT_ARCHITECTURE_DESKTOP)await checkReservation()
  await edit('b')
  const first=await app.main.eval('timers')
  await app.main.wait('timers.done.a>'+first.done.a)
  await setValue(page,seconds,'17')
  await app.main.wait('timers.done.a>='+ (first.done.a+3))
  assert.equal(await app.main.eval('timers.started.b'),first.started.b,'B started while its trigger draft was open')
  assert.equal(await ui(el(seconds)+'.value'),'17','a background run replaced the draft')
  await close('cancel')
  const editor=page
  page=app.main
  await click('[data-role=macro-tasks]')
  await wait('Array.from(document.querySelectorAll(".task-history [data-state=skipped]")).some(el=>el.textContent.includes("计时器 b")&&el.textContent.includes("自动运行"))')
  await click('[data-role=task-close]')
  page=editor
  console.log('PASS skipped triggers visible in the task center with owner and reason')
  await app.main.wait('timers.done.b>'+first.done.b)
  assert.equal(JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[1].triggers[0].seconds,1)

  await edit('a')
  const second=await app.main.eval('timers')
  await setValue(page,seconds,'2')
  await app.main.wait('timers.done.b>='+ (second.done.b+2))
  assert.equal(await app.main.eval('timers.started.a'),second.started.a,'A started while its own triggers were being edited')
  await close('save')
  await app.main.wait('timers.done.a>'+second.done.a+' && timers.done.b>'+ (second.done.b+2))
  assert.equal(JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].triggers[0].seconds,2)

  await click('[data-role=macro-pause]')
  await wait(el('[data-macro-id=b]')+'.dataset.triggerState==="paused"')
  const paused=await app.main.eval('timers.started')
  await edit('b')
  await sleep(2200)
  await close('cancel')
  assert.deepEqual(await app.main.eval('timers.started'),paused,'editing bypassed the global pause')
  await click('[data-role=macro-resume]')
  await app.main.wait('timers.done.b>'+paused.b)
  assert.deepEqual(await app.main.eval('timers.errors'),[])
  console.log('PASS native timers run during unrelated trigger edits, protect their owner and respect pause, cancel and save')
}catch(error){
  if(page)console.error(await app.main.eval("window.timers").catch(()=>null),await ui("[document.querySelector('dialog[open]')?.textContent.slice(-240),document.querySelector('.toast')?.textContent]").catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-trigger-gate-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
