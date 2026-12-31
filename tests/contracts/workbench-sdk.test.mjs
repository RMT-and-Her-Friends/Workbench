import test from 'node:test'
import assert from 'node:assert/strict'
import {createWorkbench} from '../../sdk/platform/workbench-sdk.js'

function harness(activationTimeout){
  const modules=new Map(),errors=[],listeners=new Set(),controls=[]
  const task={id:'a',source:'demo',revision:42,name:'任务',result:'private',canStop:true}
  const snapshot={active:[task],recent:[],revision:42}
  const runtime=createWorkbench({activationTimeout,
    load:name=>modules.get(name),report:e=>errors.push(e.message),
    platform:{context:()=>({}),async isolate(ctx,{entry}){const dispose=await entry(ctx);if(typeof dispose==="function")ctx.onDispose(dispose)}},
    tasks:{snapshot:()=>snapshot,control:(t,action)=>controls.push([t,action]),
      subscribe(fn){listeners.add(fn);fn(snapshot);return ()=>listeners.delete(fn)}}})
  function plugin(name,entry,manifest={}){
    modules.set(name,{entry,manifest:{permissions:[],...manifest}})
    return {name,enabled:true,frontend:true,stamp:name+'1'}
  }
  return {runtime,plugin,errors,listeners,controls,task}
}

test('catalog refresh is idempotent and replacing one provider removes its commands, events and services',async()=>{
  const {runtime,plugin,errors}=harness()
  let count=0,changes=0,events=0,closed=0,client
  const a=plugin('provider',ctx=>{
    count++
    ctx.commands.register('demo.open',()=>ctx.events.emit('provider.opened'))
    ctx.services.provide('demo',1,{read:()=>count})
    ctx.onDispose(()=>closed++)
  },{commands:[{id:'demo.open',slot:'toolbar'}],provides:{demo:1}})
  const b=plugin('user',ctx=>{
    client=ctx
    ctx.events.on('services.changed',()=>changes++)
    ctx.events.on('provider.opened',()=>events++)
  },{uses:{demo:1,missing:2},menus:['toolbar'],listens:['services.changed','provider.opened']})
  await runtime.sync([b,a])
  await runtime.sync([a,b])
  assert.equal(count,1)
  const api=client.services.get('demo',1)
  assert.equal(api.read(),1)
  assert.equal(client.services.get('missing',2),undefined)
  assert.throws(()=>client.services.get('demo',2))
  assert.throws(()=>client.events.emit('provider.opened'))
  assert.throws(()=>client.commands.execute('demo.open'))
  assert.throws(()=>client.events.on('private',()=>{}))
  client.commands.menu('toolbar')[0].run()
  assert.equal(events,1)
  await runtime.sync([b,{...a,stamp:'new'}])
  assert.equal(closed,1)
  assert.equal(changes,3)
  assert.throws(()=>api.read())
  assert.equal(client.services.get('demo',1).read(),2)
  await runtime.sync([b])
  assert.equal(client.services.get('demo',1),undefined)
  assert.equal(runtime.has('demo.open'),false)
  assert.deepEqual(errors,[])
})

test('summary permission strips results and control routes only current revisions',async()=>{
  const {plugin,runtime,controls,task,listeners}=harness()
  let read,write,summary
  await runtime.sync([
    plugin('reader',ctx=>{read=ctx.tasks;read.subscribe(s=>summary=s)},{permissions:['tasks.summary']}),
    plugin('writer',ctx=>{write=ctx.tasks},{permissions:['tasks.summary','tasks.control']})
  ])
  const item=summary.active[0]
  assert.ok(!('result' in item))
  assert.equal(item.canStop,false,'a read-only summary must not advertise a stop control')
  assert.equal(read.prompt,undefined)
  assert.throws(()=>read.control(item,'stop'))
  assert.equal(write.control({...item,revision:0},'stop'),false)
  assert.equal(write.control(item,'unknown'),false)
  write.control(item,'stop')
  assert.deepEqual(controls,[[task,'stop']])
  assert.equal(listeners.size,1)
  await runtime.sync([])
  assert.equal(listeners.size,0)
  assert.throws(()=>write.control(item,'stop'))
})

test('failed activation rolls back only its own registrations and subscriptions',async()=>{
  const {runtime,plugin,errors,listeners}=harness()
  let disposed=false
  const a=plugin('good',ctx=>{ctx.commands.register('go',()=>42)},{commands:[{id:'go'}]})
  const b=plugin('broken',ctx=>{
    ctx.tasks.subscribe(()=>{})
    ctx.commands.register('temporary',()=>{})
    ctx.onDispose(()=>disposed=true)
    ctx.commands.register('go',()=>{})
  },{permissions:['tasks.read'],commands:[{id:'temporary'},{id:'go'}]})
  await runtime.sync([a,b])
  assert.ok(disposed)
  assert.equal(errors.length,1)
  assert.equal(listeners.size,0)
  assert.equal(runtime.has('temporary'),false)
  assert.equal(runtime.execute('go'),42)
})

test('a stalled activation is disposed and cannot block later plugins',async()=>{
  const {runtime,plugin,errors}=harness(10)
  let stale
  const stalled=plugin('stalled',ctx=>{stale=ctx;return new Promise(()=>{})})
  const good=plugin('ok',ctx=>ctx.commands.register('go',()=>true),{commands:[{id:'go'}]})
  await runtime.sync([stalled,good])
  assert.ok(stale.signal.aborted)
  assert.match(errors[0],/超时/)
  assert.ok(runtime.execute('go'))
})

test('workspace bindings work without a document and accept partial catalog refreshes',async()=>{
  const workspace=await import('../../sdk/workspace.js')
  assert.equal(workspace.side,undefined)
  const notify=()=>{}
  workspace.connectWorkspace({notify,catalog:['first']})
  workspace.connectWorkspace({catalog:['next']})
  assert.equal(workspace.notify,notify)
  assert.deepEqual(workspace.catalog,['next'])
  assert.equal(workspace.openSide,undefined)
})

test('independent plugins activate during a slow load, consumers wait for their declared provider',async()=>{
  const trace=[],errors=[]
  let release
  const slow=new Promise(resolve=>{release=resolve})
  const runtime=createWorkbench({activationTimeout:1000,report:e=>errors.push(e.message),
    load:async name=>{
      if(name==='provider')await slow
      return {manifest:{permissions:[],commands:[{id:'open'}],calls:['open'],provides:{example:1},uses:{example:1}}}
    },
    platform:{context:()=>({}),isolate:async ctx=>{
      trace.push(ctx.id)
      if(ctx.id==='independent')release()
      if(ctx.id==='provider'){
        ctx.services.provide('example',1,{value:()=>42})
        ctx.commands.register('open',()=>true)
      }
      if(ctx.id==='caller')assert.equal(ctx.commands.execute('open'),true)
      if(ctx.id==='consumer')assert.equal(ctx.services.get('example',1).value(),42)
    }}})
  const plugin=(name,activation)=>({name,activation,stamp:name,frontend:true,enabled:true})
  await runtime.sync([plugin('consumer',{uses:{example:1}}),plugin('caller',{calls:['open']}),
    plugin('provider',{provides:{example:1},commands:['open']}),plugin('independent')])
  assert.deepEqual(errors,[])
  assert.deepEqual(trace.slice(0,2),['independent','provider'])
  assert.deepEqual(trace.slice(2).sort(),['caller','consumer'])
  runtime.dispose()
})

test('one deadline covers both module loading and discovery, and late results cannot mount',async()=>{
  for(const pending of ['load','discovery']){
    let finish,signal,mounted=false
    const errors=[],later=new Promise(resolve=>{finish=resolve})
    const module={manifest:{permissions:[],requiresServices:{backend:1}}}
    const runtime=createWorkbench({activationTimeout:15,report:e=>errors.push(e.message),
      load:async(_name,_stamp,stop)=>{
        signal=stop
        return pending==='load'?later:module
      },
      platform:{context:()=>({}),serviceCatalog:(_caller,stop)=>{signal=stop;return later},
        isolate:()=>{mounted=true}}})
    await runtime.sync([{name:'slow',enabled:true,frontend:true,stamp:'a'}])
    assert.ok(signal.aborted)
    assert.match(errors[0],/超时/)
    finish(pending==='load'?module:[{name:'backend',version:1,stamp:'p'}])
    await new Promise(resolve=>setImmediate(resolve))
    assert.equal(mounted,false)
    runtime.dispose()
  }
})

test('a new catalog revokes an in-progress activation without waiting for its deadline',async()=>{
  let entered
  const loaded=new Promise(resolve=>{entered=resolve})
  const {runtime,plugin,errors}=harness()
  const stale=plugin('stale',ctx=>{entered(ctx);return new Promise(()=>{})})
  const initial=runtime.sync([stale])
  const before=await loaded
  const removed=runtime.sync([])
  assert.ok(before.signal.aborted)
  await Promise.all([initial,removed])
  assert.deepEqual(errors,[])
  runtime.dispose()
})

test('bounded startup leaves slots for independent work and breaks optional cycles',async()=>{
  const {runtime,plugin,errors}=harness()
  let active=0,peak=0,done=0
  const entries=Array.from({length:15},(_,i)=>{
    const item=plugin('p'+i,async()=>{
      peak=Math.max(peak,++active)
      await new Promise(resolve=>setImmediate(resolve))
      active--
      done++
    })
    if(i<2)item.activation={provides:{['s'+i]:1},uses:{['s'+(1-i)]:1}}
    return item
  })
  await runtime.sync(entries)
  assert.equal(done,15)
  assert.equal(peak,6)
  assert.deepEqual(errors,[])
  runtime.dispose()
})

test('cross-source control does not transfer presentation or business interaction rights',async()=>{
  const {plugin,runtime,errors}=harness()
  let dashboard,observer
  await runtime.sync([
    plugin('observer',ctx=>{observer=ctx.tasks},{permissions:['tasks.read','tasks.control']}),
    plugin('dashboard',ctx=>{dashboard=ctx.tasks},{permissions:['tasks.read','tasks.render']})
  ])
  assert.deepEqual(errors,[])
  for(const key of ['actions','toolbar','prompt','attributes']){
    assert.equal(observer[key],undefined)
    assert.equal(typeof dashboard[key],'function')
  }
  assert.throws(()=>dashboard.control({id:'a'},'stop'),/tasks.control/)
  assert.throws(()=>dashboard.acknowledge({id:'a',count:1}),/tasks.control/)
})

test('旧菜单和设置入口不能把原操作交给重新激活的同名命令',async()=>{
  const {runtime,plugin}=harness()
  const calls=[]
  let generation=0
  const tool=plugin('provider',ctx=>{
    const current=++generation
    ctx.commands.register('demo.open',()=>calls.push(current))
  },{commands:[{id:'demo.open',slot:'toolbar',settings:true}]})
  await runtime.sync([{...tool,activationId:'first'}])
  const old=runtime.menu('toolbar')[0]
  old.run()
  await runtime.sync([{...tool,activationId:'second'}])
  assert.throws(()=>old.run(),/命令已变化/)
  const next=runtime.menu('toolbar')[0]
  assert.notEqual(old.registration,next.registration)
  assert.throws(()=>runtime.invokeCommand(old.target),/命令已变化/)
  const [entry]=runtime.listCommands()
  assert.equal(entry.target.activationId,'second')
  assert.equal(entry.target.plugin,'provider')
  assert.equal(entry.target.operation,'demo.open')
  assert.deepEqual(runtime.settingsTarget('provider'),entry.target)
  runtime.invokeCommand(structuredClone(entry.target))
  assert.deepEqual(calls,[1,2])
  runtime.dispose()
})
