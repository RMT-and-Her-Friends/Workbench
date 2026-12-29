// Exercise the real queues and WebView bridge without installed business plugins.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {copyFile,cp,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {installStalled,exerciseRecovery} from './service-recovery.mjs'
import {registrations,installRegistrations,checkRegistrations} from './service-registration.mjs'
import {launch,root,getTargets} from './windows.mjs'

const tmp=await mkdtemp(path.join(os.tmpdir(),'rmt-scheduling-'))
const home=path.join(tmp,'data'),dir=path.join(tmp,'app'),port=9623
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const executable=path.join(dir,'rmt-workbench.exe')
await mkdir(path.join(dir,'plugins'),{recursive:true})
for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip'])
  await copyFile(path.join(source,file),path.join(dir,file))
assert.equal((await getTargets(port)).length,0)
const app=await launch({home,port,executable})
const ui=expr=>app.main.eval(expr)
const rpc=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.code,detail:e.detail})))")
const installed=new Set()
async function install(example,name,modify){
  assert.ok(!installed.has(name),'duplicate fixture package '+name)
  installed.add(name)
  const folder=path.join(home,'plugins',name)
  const studio=example==='plugin-studio'
  const src=path.join(root,'packs',studio?'':'examples',example)
  if(studio){
    const doc=JSON.parse(await readFile(path.join(src,'plugin.json'),'utf8'))
    await mkdir(path.join(folder,'bin'),{recursive:true})
    for(const file of ['plugin.json','main.js','layout.html','style.css',...doc.extensions['local.rmt.workbench'].frontend.modules])
      await copyFile(path.join(src,file),path.join(folder,file))
    execFileSync(path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe'),
      ['/nologo','/target:exe','/utf8output','/codepage:65001','/r:System.Web.Extensions.dll','/r:System.IO.Compression.dll',
        '/r:System.Windows.Forms.dll','/r:System.Drawing.dll','/out:'+path.join(folder,'bin','packager.exe'),
        path.join(src,'StudioPackages.cs')],{windowsHide:true})
  }else await cp(src,folder,{recursive:true})
  const file=path.join(folder,'plugin.json'),doc=JSON.parse(await readFile(file,'utf8'))
  doc.name=name
  if(doc.extensions['local.rmt.workbench'].runtimeService?.script)
    await copyFile(path.join(root,'sdk','service.mjs'),path.join(folder,'service.mjs'))
  await modify?.(doc.extensions['local.rmt.workbench'],folder)
  if(modify||!studio)await writeFile(file,JSON.stringify(doc))
  const catalog=await rpc('plugins.refresh'),plugin=catalog.plugins.find(p=>p.name===name)
  assert.ok(plugin,JSON.stringify(catalog.pluginWarnings))
  const result=await rpc('plugins.setEnabled',{name,stamp:plugin.stamp,enabled:true})
  assert.ok(!result.failure,JSON.stringify(result.detail))
  return plugin.stamp
}

try{
  assert.ok(app.denyNextReview,'requires isolated distribution test and review fixtures')
  await install('text-utils','text-utils')
  const catalog=await rpc('tools.catalog')
  assert.equal(catalog.tools.filter(t=>t.plugin==='text-utils').length,3)
  const echoStamp=await install('service-provider','example-service',async({runtimeService:spec},folder)=>{
    spec.background=true
    spec.contract.operations.starts={}
    await writeFile(path.join(folder,'server.mjs'),`
      import {serve} from './service.mjs'
      import {setTimeout as delay} from 'node:timers/promises'
      await serve('echo',1,ctx=>{
        let starts=0
        ctx.on('background',()=>{starts++})
        ctx.on('idle',async()=>{
          ctx.emit('probing',{})
          await delay(2200)
          ctx.emit('probed',{})
          return true
        })
        ctx.register('starts',()=>starts)
        ctx.register('say',({text})=>({text}))
      })
    `)
  })
  await install('service-provider','example-automation',async({runtimeService:spec,requires},folder)=>{
    requires.capabilities=['services.toolFilters.v1']
    spec.provides={slow:1}
    spec.contract={requires:['slow.read'],operations:{record:{write:true},deferred:{write:true},count:{},lost:{write:true},list:{}},
      toolSets:{stats:{set:'interactive',tools:[{plugin:'text-utils',server:'local',rawName:'text_stats'}]}}}
    await writeFile(path.join(folder,'server.mjs'),`
      import {serve} from './service.mjs'
      import {setTimeout as delay} from 'node:timers/promises'
      await serve('slow',1,async ctx=>{
        await delay(2400)
        let count=0
        ctx.register('record',()=>++count)
        ctx.register('count',()=>count)
        ctx.register('deferred',async({key},{signal})=>{
          ctx.emit('entered',{key})
          try{
            await delay(3000,undefined,{signal})
            return ++count
          }finally{
            if(signal.aborted)ctx.emit('aborted',{key})
          }
        })
        ctx.register('list',async()=>{
          const batch=await ctx.tools.entries('stats')
          try{return batch.tools.map(({spec})=>[spec.plugin,spec.server,spec.rawName])}
          finally{batch.release()}
        })
        ctx.register('lost',()=>process.exit(0))
      })
    `)
  })
  if(process.env.RMT_ARCHITECTURE_DESKTOP){
    const request=app.reviews.find(r=>r.kind==='enable'&&r.text.includes('插件　example-automation\n'))
    assert.ok(request?.text.includes('交互仅 text-utils/local/text_stats'))
    console.log('PASS isolated approval pipe received the exact tool scope without a native dialog')
  }
  await install('service-provider','example-guard',async({runtimeService:spec},folder)=>{
    spec.background=true
    spec.provides={guard:1}
    spec.taskSource='guard'
    spec.contract={requires:['guard.read'],quiesce:true,operations:{counts:{},run:{write:true}}}
    await writeFile(path.join(folder,'server.mjs'),`
      import {serve} from './service.mjs'
      await serve('guard',1,ctx=>{
        let reserved=0,released=0
        ctx.on('quiesce',({signal})=>{
          reserved++
          ctx.emit('held',{reserved})
          signal.addEventListener('abort',()=>{released++;ctx.emit('resumed',{released})},{once:true})
          return true
        })
        ctx.register('counts',()=>({reserved,released}))
        ctx.register('run',({id})=>{ctx.tasks.start({id,name:'本机测试任务',stop(){}});return id})
      })
    `)
  })
  const mode=await installStalled(install,tmp)
  await installRegistrations(install,tmp)
  const stamp=await install('service-client','example-client',({frontend})=>{
    frontend.uses={slow:1,guard:1,stall:1}
    for(const service of registrations){
      frontend.uses[service]=1
      frontend.servicePermissions[service]=['sample.read']
    }
    frontend.servicePermissions.stall=['stall.read']
    frontend.servicePermissions.guard=['guard.read']
    frontend.servicePermissions.slow=['slow.read']
  })
  const args={caller:'example-client',stamp,service:'slow',version:1,params:{}}
  const slow=operation=>rpc('services.call',{...args,operation})
  const echo=()=>rpc('services.call',{...args,service:'echo',operation:'say',params:{text:'ok'}})
  assert.deepEqual(await echo(),{text:'ok'})
  const starts=()=>rpc('services.call',{...args,service:'echo',operation:'starts'})
  assert.equal(await starts(),1)
  const start=Date.now()
  await ui(`import('./protocol.js').then(m=>{
    const request=(timeout,signal)=>m.request('services.call',{...${JSON.stringify(args)},operation:'record',timeout},signal).catch(e=>e.code)
    window.deadlineResult=request(180)
    const stop=new AbortController()
    window.cancelResult=request(5000,stop.signal)
    setTimeout(()=>stop.abort(),60)
    return true
  })`)
  assert.deepEqual(await echo(),{text:'ok'})
  const elapsed=Date.now()-start
  assert.ok(elapsed<1800,'unrelated call was held by handshake '+elapsed+' ms')
  assert.equal(await ui('window.deadlineResult'),'notDispatched')
  assert.ok(Date.now()-start<1800,'timeout budget must include startup')
  assert.equal(await ui('window.cancelResult'),'writeUnknown')
  assert.equal(await slow('count'),0,'expired and cancelled writes must not run after ready')
  console.log('PASS independent dispatch in '+elapsed+' ms during a 2400 ms handshake, no late writes')
  // Prove cancellation reaches the service, independently of the caller's
  // local promise rejecting. An in-flight write can only report uncertainty.
  await ui(`import('./protocol.js').then(m=>{
    const phase=(event,key)=>window[event].push(key)
    window.entered=[]
    window.aborted=[]
    for(const event of ['entered','aborted']){
      m.runtimeEvents.addEventListener('services.event.slow.'+event,e=>phase(event,e.detail.key))
    }
    window.interrupt=new AbortController()
    const request=(key,timeout,signal)=>m.request('services.call',
      {...${JSON.stringify(args)},operation:'deferred',params:{key},timeout},signal).catch(e=>e.code)
    window.afterStart=request('explicit',5000,interrupt.signal)
    window.afterTimeout=request('deadline',750)
    return true
  })`)
  await app.main.wait('window.entered.length===2')
  await ui('window.interrupt.abort();true')
  assert.equal(await ui('window.afterStart'),'writeUnknown')
  assert.equal(await ui('window.afterTimeout'),'writeUnknown')
  await app.main.wait('window.aborted.length===2')
  assert.deepEqual(await ui('window.aborted.toSorted()'),['deadline','explicit'])
  assert.equal(await slow('count'),0)
  console.log('PASS explicit abort and timeout reach two dispatched writes, both cancelled before commit')
  assert.deepEqual(await slow('list'),[['text-utils','text-utils/local','text_stats']])
  console.log('PASS exact tool selection limits an external service to one of three installed tools')
  await ui(`import('./protocol.js').then(m=>{
    m.runtimeEvents.addEventListener('services.event.echo.probed',()=>{window.probed=true},{once:true})
    m.runtimeEvents.addEventListener('services.event.echo.probing',()=>{window.probing=true},{once:true})
    window.disableResult=m.request('plugins.setEnabled',{name:'example-service',stamp:${JSON.stringify(echoStamp)},enabled:false})
      .then(()=>true,e=>e.detail)
    return true
  })`)
  await app.main.wait('window.probing===true')
  const probe=Date.now()
  assert.equal(await slow('count'),0)
  assert.ok(Date.now()-probe<900,'a slow idle probe blocked another provider')
  assert.equal((await echo()).failure,'notDispatched')
  assert.equal(await ui('window.disableResult'),'该服务仍在使用中，请先结束相关操作。')
  assert.equal(await starts(),1)
  assert.deepEqual(await echo(),{text:'ok'})
  console.log('PASS one background start, bounded idle probe, unrelated provider still responsive, no disable on timeout')
  // The timed-out legacy probe still owns a handler until it returns.
  await app.main.wait('window.probed===true')
  const counts=()=>rpc('services.call',{...args,service:'guard',operation:'counts'})
  assert.deepEqual(await counts(),{reserved:0,released:0})
  await ui(`import('./protocol.js').then(m=>{
    m.runtimeEvents.addEventListener('services.event.guard.held',()=>{window.guardHeld=true},{once:true})
    m.runtimeEvents.addEventListener('services.event.guard.resumed',()=>{window.guardResumed=true},{once:true})
    window.restartRejected=m.request('updates.restart',{ticket:'fixture',confirmed:true}).then(()=>false,e=>e.detail)
    return true
  })`)
  await app.main.wait('window.guardHeld===true')
  assert.equal((await counts()).failure,'notDispatched')
  assert.equal(await ui('window.restartRejected'),'仍有任务或服务正在运行，请结束相关操作后再重启。')
  await app.main.wait('window.guardResumed===true')
  assert.deepEqual(await counts(),{reserved:1,released:1})
  console.log('PASS peer idle timeout releases the acknowledged reservation on the original connection')
  await exerciseRecovery({app,ui,rpc,args,slow,counts,mode})
  assert.equal((await slow('lost')).failure,'writeUnknown')
  assert.deepEqual(await echo(),{text:'ok'})
  console.log('PASS write outcome remains unknown on provider loss and the other service stays live')
  await checkRegistrations({rpc,ui,stamp,tmp})
  await install('independent-model','example-model')
  const consumer={caller:'plugin-studio',stamp:await install('plugin-studio','plugin-studio')}
  const services=await rpc('services.list',consumer)
  const model=services.find(s=>s.name==='ai')
  assert.equal(model?.plugin,'example-model')
  assert.deepEqual(model.operations.toSorted(),['assistance','cancelComplete','complete'])
  assert.ok(!services.some(s=>s.name==='echo'))
  const call={...consumer,service:'ai',version:1,params:{},operation:'assistance'}
  const stale=await rpc('services.call',{...call,expectedProvider:'replaced'})
  assert.equal(stale.failure,'notDispatched')
  assert.match(stale.detail,/更换/)
  assert.equal((await rpc('services.call',{...call,caller:'example-client',stamp})).failure,'notDispatched')
  await app.main.wait('!!document.querySelector("button[data-workspace=plugin-studio]")')
  const studio=await app.main.workspace('plugin-studio')
  const control=id=>'document.getElementById('+JSON.stringify(id)+')'
  const click=async id=>{
    const el=control(id)
    await studio.wait(el+'?.getClientRects().length&&!'+el+'.disabled')
    await studio.eval(el+'.click();true')
  }
  try{
    await click('develop')
    await studio.wait(control('aiModel')+'.textContent==="offline-demo"')
    await studio.eval(control('aiRequest')+'.value="演示离线工作区";'+control('aiRequest')+'.oninput();true')
    await click('aiGenerate')
    await click('aiStop')
    await studio.wait(control('aiStatus')+'.textContent.includes("已停止")')
    assert.equal(await studio.eval(control('aiReview')+'.hidden'),true)
    await click('aiGenerate')
    await studio.wait('!'+control('aiReview')+'.hidden')
    assert.match(await studio.eval(control('aiSummary')+'.textContent'),/离线演示草稿/)
    await click('aiClose')
  }catch(error){
    console.error(await studio.eval(control('aiStatus')+'?.textContent'))
    throw error
  }
  console.log('PASS independent ai v1 provider with stock Plugin Studio, permission filtering, cancellation and draft review')
}finally{
  try{await app.close()}finally{
    assert.equal(path.dirname(tmp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(tmp).startsWith('rmt-scheduling-'))
    await rm(tmp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
