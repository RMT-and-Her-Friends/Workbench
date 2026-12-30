// Three cold starts with one disposable profile, one executable and a local model.
import assert from 'node:assert/strict'
import {copyFile,cp,mkdir,mkdtemp,readFile,writeFile,realpath} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {launch,root,getTargets,setValue} from './windows.mjs'

const folder=await mkdtemp(path.join(os.tmpdir(),'rmt-architecture-'))
const home=path.join(folder,'home'),appDir=path.join(folder,'app'),plugins=path.join(appDir,'plugins')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE||path.join(root,'target/debug/rmt-workbench.exe'))
const executable=path.join(appDir,'rmt-workbench.exe'),port=9592
await mkdir(plugins,{recursive:true})
for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(source,file),path.join(appDir,file))
const stage=async names=>{for(const id of names)await cp(path.join(source,'plugins',id),path.join(plugins,id),{recursive:true})}
const server=createServer(async(req,res)=>{
  for await(const chunk of req)void chunk
  res.setHeader('content-type','application/json')
  await new Promise(r=>setTimeout(r,3000))
  res.end(JSON.stringify({id:'test',model:'local',choices:[{index:0,message:{role:'assistant',content:'本机模型回答'},finish_reason:'stop'}]}))
})
server.listen(0,'127.0.0.1')
await once(server,'listening')
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr,{timeout:11000})
const call=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.detail||e.message})))")
const role=id=>'document.querySelector('+JSON.stringify('[data-role="'+id+'"]')+')'
const click=async id=>{await wait('!!'+role(id));await ui(role(id)+'.click();true')}
async function start(recovery=false){
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port,executable,recovery})
}
async function stop(){await app.close();app=undefined}
async function install(from,name,files=[],taskMode=false){
  const dir=path.join(home,'plugins',name)
  await cp(path.join(root,'packs',from),dir,{recursive:true})
  for(const file of files)await copyFile(path.join(root,'sdk',file),path.join(dir,file))
  if(taskMode){
    const file=path.join(dir,'plugin.json'),spec=JSON.parse(await readFile(file,'utf8'))
    if(taskMode==='rust'){
      const linked=JSON.parse(await readFile(path.join(root,'sdk/native/examples/admitted-task.json'),'utf8'))
      spec.extensions=linked.extensions
      const {executable}=spec.extensions['local.rmt.workbench'].runtimeService
      await mkdir(path.dirname(path.join(dir,executable)),{recursive:true})
      await copyFile(path.join(process.env.CARGO_TARGET_DIR,'debug','examples','admitted_task.exe'),path.join(dir,executable))
    }else{
      const {runtimeService:runtime,requires}=spec.extensions['local.rmt.workbench']
      requires.capabilities=['tasks.admission.v1']
      runtime.taskSource='example-echo'
      runtime.permissions=['journal.write','tools.catalog']
      const entry=path.join(dir,'server.mjs')
      await writeFile(entry,(await readFile(entry,'utf8')).replace("ctx.register('say'",`
      ctx.register('transfer',async()=>{
        const catalog=await ctx.tools.snapshot()
        if(!catalog.plugins||'root' in ctx||ctx.storage||ctx.windowSession)throw Error('unexpected access')
        ctx.log('info','测试服务就绪')
        return ctx.tasks.start({name:'SDK 传输',stop:async()=>{}}).id
      })
      ctx.register('admitted',async(_,{signal})=>{
        const job=await ctx.tasks.admit({id:'1',name:'登记测试',stop:()=>{}},{signal})
        return {runId:job.id,taskId:job.taskId}
      })
      ctx.register('say'`))
    }
    await writeFile(file,JSON.stringify(spec))
  }
  if(name==='example-client'){
    // Exercise a UI executor through the same opaque frame as the service consumer.
    const file=path.join(dir,'plugin.json')
    const manifest=JSON.parse(await readFile(file,'utf8'))
    const frontend=manifest.extensions['local.rmt.workbench'].frontend
    frontend.permissions.push('tasks.provide')
    frontend.taskSource='example-client'
    await writeFile(file,JSON.stringify(manifest))
    const entry=path.join(dir,'main.js')
    const source=await readFile(entry,'utf8')
    await writeFile(entry,source.replace(/activate\(ctx\)\s*\{/,`activate(ctx){
      const executor=ctx.tasks.register('example-client',{
        describe:()=>({name:'测试传输',kind:'传输',state:'running',canStop:true}),
        control(job,action){if(action==='stop')executor.finish(job,{state:'stopped'})}
      })
      executor.update({id:crypto.randomUUID()})
    `))
  }
  const catalog=await call('plugins.refresh')
  const p=catalog.plugins.find(p=>p.name===name)
  assert.ok(p,JSON.stringify(catalog.pluginWarnings))
  if(name==='example-service'&&!taskMode&&app.denyNextReview){
    app.denyNextReview('enable')
    const rejected=await call('plugins.setEnabled',{name,stamp:p.stamp,enabled:true})
    assert.match(rejected.failure,/未批准/)
    assert.deepEqual(await call('services.list'),[])
    console.log('PASS denying independent host review leaves the service disabled')
  }
  const result=await call('plugins.setEnabled',{name,stamp:p.stamp,enabled:true})
  assert.ok(!result.failure,result.failure)
  return p.stamp
}
async function reload(){
  await ui('window.beforeReload=true;setTimeout(()=>location.reload(),20);true')
  await wait('!window.beforeReload&&document.documentElement.dataset.ready==="true"')
}
async function enableAI(enabled){
  const name='rmt-ai-service'
  const {stamp}=(await call('tools.catalog')).plugins.find(p=>p.name===name)
  const result=await call('plugins.setEnabled',{name,stamp,enabled})
  assert.ok(!result.failure,result.failure)
  assert.equal((await call('services.list')).some(s=>s.name==='ai'),enabled)
}
const snapshot=()=>call('tasks.snapshot')
const checkTasks=expr=>wait("import('./protocol.js').then(async m=>{const {active,recent}=await m.request('tasks.snapshot',{});return "+expr+"})")
try{
  await start(true)
  assert.deepEqual(await call('services.list'),[])
  await install('examples/service-provider','example-service',['service.mjs'])
  assert.equal((await call('services.list'))[0].name,'echo')
  console.log('PASS minimal recovery, diagnostics and external service installation')
  await stop()
  await stage(['rmt-workbench-ui.zip','rmt-macro-service','rmt-ai-service'])
  await start()
  const stamp=await install('examples/service-client','example-client')
  const args={caller:'example-client',stamp,service:'echo',version:1,operation:'say',params:{text:'test'}}
  await click('echo-test')
  assert.equal(await ui(`(()=>{const f=document.querySelector('iframe[title="example-client"]')
    return f?.getAttribute('sandbox')==='allow-scripts'&&f.contentDocument===null})()`),true)
  await wait(role('echo-test')+'.dataset.events==="1"')
  await checkTasks('active.some(t=>t.source==="example-client"&&t.canStop)')
  const job=(await snapshot()).active.find(t=>t.source==='example-client')
  await ui(`window.rmtTaskControl(`+JSON.stringify(job.id)+','+job.revision+',"stop");true')
  await checkTasks('recent.some(t=>t.source==="example-client"&&t.state==="stopped")')
  console.log('PASS opaque UI plugin reports and stops its own task via SDK')
  assert.ok((await call('services.call',{...args,version:2})).failure)
  assert.ok((await call('services.call',{...args,service:'ai',operation:'history'})).failure)
  assert.ok((await call('services.call',{...args,params:{wait:2000},timeout:150})).failure)
  const catalog=await call('tools.catalog')
  const provider=catalog.plugins.find(p=>p.name==='example-service')
  const caller=catalog.plugins.find(p=>p.name===args.caller)
  const before=(await call('services.list',{caller:caller.name,stamp})).find(p=>p.name==='echo')
  assert.ok(provider.activationId&&caller.activationId)
  assert.equal(before.activationId,provider.activationId)
  const refreshed=await call('plugins.refresh')
  assert.equal(refreshed.plugins.find(p=>p.name===provider.name).activationId,provider.activationId)
  await ui("import('./protocol.js').then(m=>{window.pendingCall=m.request('services.call',"+JSON.stringify({...args,params:{text:'late',wait:5000}})+").catch(e=>e.code);return true})")
  const toggle=enabled=>call('plugins.setEnabled',{name:provider.name,stamp:provider.stamp,enabled})
  await toggle(false)
  assert.equal(await ui('window.pendingCall'),'disconnected')
  await wait('!'+role('echo-test'))
  await toggle(true)
  const after=(await call('services.list',{caller:caller.name,stamp,callerActivation:caller.activationId})).find(p=>p.name==='echo')
  assert.equal(after.stamp,before.stamp)
  assert.notEqual(after.activationId,before.activationId)
  const pinned={...args,expectedProvider:after.stamp,expectedActivation:after.activationId,callerActivation:caller.activationId}
  const errorFor=params=>ui("import('./protocol.js').then(m=>m.request('services.call',"+JSON.stringify(params)+").catch(e=>e.code))")
  assert.equal(await errorFor({...pinned,expectedActivation:before.activationId}),'notDispatched')
  assert.equal(await errorFor({...pinned,callerActivation:provider.activationId}),'notDispatched')
  await click('echo-test')
  await wait(role('echo-test')+'.dataset.events==="1"')
  assert.deepEqual(await call('services.call',pinned),{text:'test'})
  await wait(role('echo-test')+'.dataset.events==="2"')
  console.log('PASS rescans retain the activation, re-enabling identical bytes rejects stale calls and delivers only current events')
  await checkTasks('active.some(t=>t.source==="example-client")')
  await toggle(false)
  await checkTasks('!active.some(t=>t.source==="example-client")&&recent.some(t=>t.source==="example-client"&&t.state==="error")')
  console.log('PASS deactivating the executor closes its outstanding task')
  console.log('PASS discovery, event, version, permission, timeout, in-flight disconnect and fresh subscription')
  // Switch to the same public SDK with an explicit native task source.
  // Earlier calls deliberately used the request-only provider for cancellation.
  const upgraded=await install('examples/service-provider','example-service',['service.mjs'],true)
  assert.notEqual(upgraded,provider.stamp)
  assert.equal((await call('services.list')).find(s=>s.name==='echo').plugin,'example-service')
  const runId=await call('services.call',{...args,operation:'transfer',params:{}})
  assert.equal(typeof runId,'string',JSON.stringify(runId))
  await checkTasks('active.some(t=>t.source==="example-echo"&&t.canStop)')
  const jobFromService=(await snapshot()).active.find(t=>t.source==='example-echo')
  assert.equal(jobFromService.runId,runId)
  assert.notEqual(jobFromService.id,runId)
  assert.ok((await call('tasks.control',{id:runId,source:jobFromService.source,action:'stop'})).failure)
  assert.equal((await call('tasks.control',{...jobFromService,action:'stop'})).dispatched,true)
  await checkTasks('recent.some(t=>t.source==="example-echo"&&t.state==="stopped")')
  console.log('PASS third-party script service uses catalog and native task protocol without data or session grants')
  let previous
  for(const kind of ['JavaScript','Rust']){
    const revision=kind==='JavaScript'?upgraded:await install('examples/service-provider','example-service',[],'rust')
    if(kind==='Rust')assert.notEqual(revision,upgraded)
    for(let i=0;i<2;i++){
      const response=await call('services.call',{...args,operation:'admitted',params:{}})
      assert.equal(typeof response.taskId,'string',JSON.stringify(response))
      assert.equal(response.runId,'1')
      const key=JSON.stringify(response.taskId)
      await checkTasks(`active.some(t=>t.id===${key}&&t.state==="running"&&t.canStop)`)
      const row=(await snapshot()).active.find(t=>t.id===response.taskId)
      assert.equal(row.runId,'1')
      assert.equal(row.source,'example-echo')
      if(previous){
        assert.notEqual(row.id,previous.id)
        assert.ok((await call('tasks.control',{...previous,action:'stop'})).failure)
        const {active,recent}=await snapshot()
        assert.equal(active.find(t=>t.id===row.id)?.state,'running')
        assert.equal(recent.filter(t=>t.id===previous.id&&t.state==='stopped').length,1)
        assert.equal(await call('tasks.lookup',{source:row.source,id:'1'}),null)
        assert.equal((await call('tasks.lookup',{source:row.source,taskId:previous.id})).state,'stopped')
      }
      let release
      const inspect=id=>call('services.call',{...args,operation:'inspectTask',params:{taskId:id}})
      if(kind==='Rust'){
        const service=(await call('services.list')).find(p=>p.name==='echo')
        assert.equal(service.registration,'verified')
        assert.equal(service.canDrain,true)
        const base={name:service.plugin,stamp:revision,instance:service.health.instance,service:'echo',activationId:service.activationId}
        const wait=await call('services.drain',{...base,action:'begin'})
        assert.ok(wait.waitId,JSON.stringify(wait))
        assert.ok((await call('services.call',args)).failure)
        assert.ok((await inspect(previous.id)).failure)
        assert.equal(await inspect(row.id),'1')
        release=()=>call('services.drain',{...base,action:'cancel',waitId:wait.waitId})
      }
      assert.equal((await call('tasks.control',{...row,action:'stop'})).dispatched,true)
      await checkTasks(`recent.some(t=>t.id===${key}&&t.state==="stopped")`)
      if(release){
        assert.ok((await inspect(row.id)).failure)
        assert.equal((await release()).phase,'cancelled')
        assert.equal(await call('services.call',args),'test')
      }
      previous=row
    }
    console.log('PASS',kind,'service admission survives local ID reuse and rejects a delayed stop for the old task')
    await checkTasks("active.some(t=>t.source==='example-client')")
    const retired=await call('plugins.setEnabled',{name:'example-service',stamp:revision,enabled:false})
    assert.ok(!retired.failure,retired.failure)
    await checkTasks('!active.some(t=>t.source==="example-client")')
  }
  const build=await install('build-test','build-test')
  const entry={caller:'build-test',stamp:build,project:'verify'}
  assert.ok((await call('process.run',entry)).failure)
  const exe=await realpath(process.execPath)
  const step=(name,js)=>({name,exe,args:['-e',js]})
  const cwd=await realpath(home)
  const projects={verify:{cwd,stages:[step('测试','process.stdout.write("x".repeat(20000)+"ok")')]},
    fail:{cwd,stages:[step('失败','console.error("failed");process.exit(9)'),step('跳过','console.log("never")')]},
    cancel:{cwd,stages:[step('等待',`const child=require('node:child_process').spawn(process.execPath,['-e','setTimeout(()=>{},60000)'],{stdio:'ignore'});console.log(child.pid)`)]}}
  await writeFile(path.join(home,'process-grants.json'),JSON.stringify({'build-test':{stamp:build,projects}}))
  assert.ok((await call('process.run',{...entry,callerActivation:caller.activationId})).failure)
  for(const project of Object.keys(projects)){
    const run=await call('process.run',{...entry,project})
    assert.ok(run.id,run.failure)
    assert.equal(typeof run.taskId,'string')
    assert.notEqual(run.taskId,run.id)
    let descendant
    if(project==='cancel'){
      await checkTasks('active.length===1')
      for(let tries=0;tries<80;tries++){
        const page=await call('process.output',{...entry,id:run.id,step:1})
        if(page.data){
          descendant=Number(Buffer.from(page.data,'base64').toString().trim())
          break
        }
        await new Promise(resolve=>setTimeout(resolve,50))
      }
      assert.ok(Number.isInteger(descendant)&&descendant>0)
      process.kill(descendant,0) // Zero checks liveness only.
      const [job]=(await snapshot()).active
      assert.equal((await call('tasks.control',{...job,action:'stop'})).dispatched,true)
    }
    await checkTasks('recent[0]?.runId==='+JSON.stringify(run.id))
    const [done]=(await snapshot()).recent
    assert.equal(done.id,run.taskId)
    assert.equal(done.timeline[0].state,'queued')
    assert.equal(done.state,{verify:'success',fail:'error',cancel:'stopped'}[project])
    assert.equal(done.artifacts.length,1)
    if(project==='cancel'){
      for(let tries=0;tries<40;tries++){
        try{process.kill(descendant,0)}catch(err){assert.equal(err.code,'ESRCH');break}
        await new Promise(resolve=>setTimeout(resolve,50))
      }
      assert.throws(()=>process.kill(descendant,0),{code:'ESRCH'})
    }
    if(project==='verify'){
      assert.match(await readFile(done.artifacts[0],'utf8'),/ok/)
      const page=await call('process.output',{...entry,id:run.id,step:1})
      assert.equal(page.offset,16384)
      const tail=await call('process.output',{...entry,id:run.id,step:1,offset:page.offset})
      assert.equal(tail.offset,20002)
      const stream=Buffer.concat([page,tail].map(p=>Buffer.from(p.data,'base64')))
      assert.deepEqual(stream,await readFile(done.artifacts[0]))
    }
  }
  console.log('PASS process grants, paged output, stop on failure, descendant cleanup and retry')
  await install('examples/alternative','alternative-workspace')
  await click('alternative')
  await click('save-run')
  await checkTasks('active.length===2')
  const [a,b]=(await snapshot()).active
  assert.equal(a.name,b.name)
  assert.notEqual(a.id,b.id)
  await reload()
  await click('alternative')
  assert.deepEqual((await snapshot()).active.map(t=>t.id).sort(),[a.id,b.id].sort())
  await wait('!!'+role('stop-'+b.id))
  await ui('window.remainingControl='+role('stop-'+b.id)+';true')
  await click('stop-'+a.id)
  await checkTasks('active.length===1&&recent[0]?.state==="stopped"')
  assert.equal((await snapshot()).active[0].id,b.id)
  await wait('!'+role('stop-'+a.id))
  assert.equal(await ui('window.remainingControl==='+role('stop-'+b.id)),true,
    'the surviving task must retain its control across the adjacent task update')
  await click('stop-'+b.id)
  await checkTasks('active.length===0&&recent[0]?.state==="stopped"')
  assert.equal((await snapshot()).recent[0].id,b.id)
  await wait('!window.remainingControl.isConnected')
  await ui('delete window.remainingControl')
  console.log('PASS same-name runs survive page reload, scoped control via alternative workspace')
  await wait('!!'+role('ask'))
  for(const [key,value] of Object.entries({base:'http://127.0.0.1:'+server.address().port+'/v1',model:'local',question:'你好'})){
    await ui("document.querySelector('[data-field="+key+"]').value="+JSON.stringify(value))
  }
  await click('ask')
  await checkTasks('active.length===1&&active[0].source==="chat"')
  await reload()
  await click('alternative')
  await wait("document.querySelector('dialog[open] pre')?.textContent.includes('本机模型回答')")
  await click('alternative-close')
  await checkTasks('active.length===0')
  console.log('PASS public AI generation and stream without official chat')
  await enableAI(false)
  await reload()
  await click('alternative')
  await wait('!!'+role('ai-unavailable'))
  assert.equal(await ui('!!'+role('ask')),false)
  await click('save-run')
  await checkTasks('active.length===2')
  const pair=(await snapshot()).active
  assert.equal(pair[0].name,pair[1].name)
  for(const job of pair){
    await click('stop-'+job.id)
    await checkTasks('recent.some(t=>t.id==='+JSON.stringify(job.id)+'&&t.state==="stopped")')
  }
  await checkTasks('active.length===0')
  await click('alternative-close')
  await enableAI(true)
  console.log('PASS independent macro save, run and stop with the AI service disabled')
  await stop()
  await stage(['rmt-macro.zip','rmt-chat.zip','rmt-task-center.zip','rmt-island.zip'])
  await start()
  const editor=await app.main.workspace('rmt-macro')
  await editor.wait("document.querySelectorAll('[data-macro-id]').length>=4")
  const chat=await app.main.workspace('rmt-chat')
  await chat.wait("!!document.querySelector('[data-role=chat-item]')")
  await chat.eval("document.querySelector('[data-role=chat-item]').click();true")
  await chat.wait("document.querySelector('.messages')?.textContent.includes('本机模型回答')")
  assert.ok((await snapshot()).recent.some(t=>t.id===a.id&&t.state==='stopped'))
  for(const job of pair)assert.ok((await snapshot()).recent.some(t=>t.id===job.id&&t.state==='stopped'))
  console.log('PASS official workspaces restore the same library, conversation and task history')
  const draft='保留在本机的后续草稿'
  await setValue(chat,'[data-role=composer]',draft)
  await click('alternative')
  await click('save-run')
  await checkTasks('active.length===2')
  const live=(await snapshot()).active
  assert.equal(live[0].name,live[1].name)
  await reload()
  const restored=await app.main.workspace('rmt-chat')
  await restored.wait("!!document.querySelector('[data-role=chat-item]')")
  await restored.eval("document.querySelector('[data-role=chat-item]').click();true")
  await restored.wait("document.querySelector('[data-role=composer]').value==="+JSON.stringify(draft))
  assert.deepEqual((await snapshot()).active.map(t=>t.id).sort(),live.map(t=>t.id).sort())
  await click('alternative')
  await click('stop-'+live[1].id)
  await checkTasks('active.length===1')
  assert.equal((await snapshot()).active[0].id,live[0].id)
  await click('stop-'+live[0].id)
  await checkTasks('active.length===0')
  for(const job of live)assert.equal((await snapshot()).recent.filter(t=>t.id===job.id&&t.state==='stopped').length,1)
  await click('alternative-close')
  await setValue(restored,'[data-role=composer]','')
  console.log('PASS unsent follow-up, two equal task names and unique terminal records after reload on the same profile')
}catch(e){
  console.error(folder)
  if(app)console.error(await ui("({dialog:document.querySelector('dialog[open] pre')?.textContent,toast:document.querySelector('.toast')?.textContent})").catch(()=>null))
  throw e
}finally{
  if(app)await stop()
  server.close()
}
