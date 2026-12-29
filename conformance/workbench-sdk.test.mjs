import test from 'node:test'
import assert from 'node:assert/strict'
import {createWorkbench} from '../sdk/platform/workbench-sdk.js'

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
  const workspace=await import('../sdk/workspace.js')
  assert.equal(workspace.side,undefined)
  const notify=()=>{}
  workspace.connectWorkspace({notify,catalog:['first']})
  workspace.connectWorkspace({catalog:['next']})
  assert.equal(workspace.notify,notify)
  assert.deepEqual(workspace.catalog,['next'])
  assert.equal(workspace.openSide,undefined)
})
