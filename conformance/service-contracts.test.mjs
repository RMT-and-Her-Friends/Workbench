import test from 'node:test'
import assert from 'node:assert/strict'
import {updateServiceContracts,serviceContract,canSubscribe,hasServiceContract} from '../sdk/platform/service-contracts.js'
import {createWorkbench} from '../sdk/platform/workbench-sdk.js'

test('service rules follow the current unambiguous provider and its version',()=>{
  const catalog={enabled:true,runtimeService:{provides:{example:2},contract:{
    requires:['example.read'],operations:{publish:{write:true,timeout:8000}}
  }}}
  updateServiceContracts([catalog,{...catalog,enabled:false}])
  assert.equal(canSubscribe('example',2),false)
  assert.equal(canSubscribe('example',1,['example.read']),false)
  assert.equal(canSubscribe('example',2,['example.read']),true)
  assert.deepEqual(serviceContract('example','publish'),{write:true,timeout:8000})
  assert.equal(serviceContract('example','constructor').write,false)
  for(const list of [[catalog,catalog],[]]){
    updateServiceContracts(list)
    assert.equal(hasServiceContract('example'),false)
    assert.equal(canSubscribe('example',2,['example.read']),false)
    assert.deepEqual(serviceContract('example','publish'),{write:false,timeout:undefined})
  }
})

test('discovered operations are immutable and a revision change detaches stale subscriptions',async()=>{
  const provider=stamp=>({enabled:true,stamp,runtimeService:{provides:{example:2},contract:{requires:['example.read']}}})
  updateServiceContracts([provider('old')])
  let revision='old',consumer,listener
  const calls=[],events=[]
  const runtime=createWorkbench({
    load:async()=>({manifest:{permissions:[],uses:{example:2},servicePermissions:{example:['example.read']}}}),
    report:assert.fail,platform:{context:()=>({}),isolate:ctx=>{consumer=ctx},
      canSubscribe,watchService:(_,fn)=>{listener=fn},
      serviceCatalog:async identity=>{
        assert.deepEqual(identity,{caller:'client',stamp:'client-1'})
        return [{name:'example',version:2,stamp:revision,operations:['read']}]
      },
      callService:args=>calls.push(args.expectedProvider)
    }
  })
  await runtime.sync([{name:'client',stamp:'client-1',enabled:true,frontend:true}])
  const discover=()=>consumer.services.discover('example',2)
  const before=await discover()
  assert.equal(before.supports('read'),true)
  assert.equal(before.supports('write'),false)
  assert.equal(before.supports('constructor'),false)
  assert.throws(()=>before.operations.push('write'))
  before.on('change',data=>events.push(data))
  listener(1)
  revision='new'
  updateServiceContracts([provider(revision)])
  listener(2)
  assert.deepEqual(events,[1])
  assert.throws(()=>before.on('change',()=>{}),/未授权/)
  await before.call('read',{})
  const after=await discover()
  after.on('change',data=>events.push(data))
  listener(3,'old')
  listener(4,'new')
  assert.deepEqual(events,[1,4])
  await after.call('read',{})
  assert.deepEqual(calls,['old','new'])
  runtime.dispose()
})

test('activation changes detach old subscriptions and keep discovered calls bound to the original provider',async()=>{
  const client={name:'client',stamp:'c',activationId:'consumer-1',frontend:true,enabled:true}
  const source=activationId=>({name:'source',stamp:'same',activationId,enabled:true,
    runtimeService:{provides:{clock:1},contract:{requires:['clock.read']}}})
  const calls=[],heard=[],listeners=[]
  let ctx,active='first'
  const runtime=createWorkbench({
    load:async()=>({manifest:{permissions:[],uses:{clock:1},servicePermissions:{clock:['clock.read']}}}),
    report:assert.fail,platform:{context:()=>({}),isolate:api=>{ctx=api},canSubscribe,
      serviceCatalog:async()=>[{name:'clock',version:1,stamp:'same',activationId:active,operations:['read']}],
      watchService:(_,fn)=>listeners.push(fn),callService:args=>calls.push(args)}
  })
  const sync=async()=>{
    const list=[client,source(active)]
    updateServiceContracts(list)
    await runtime.sync(list)
  }
  await sync()
  const first=await ctx.services.discover('clock',1)
  first.on('tick',v=>heard.push(v))
  listeners[0](1,'same','first')
  active='second'
  await sync()
  const next=await ctx.services.discover('clock',1)
  next.on('tick',v=>heard.push(v))
  for(const fn of listeners){
    fn(0)
    fn(0,'same')
    fn(2,'same','first')
    fn(3,'same','second')
  }
  assert.deepEqual(heard,[1,3])
  await first.call('read',{})
  await next.call('read',{})
  assert.deepEqual(calls.map(x=>[x.callerActivation,x.expectedProvider,x.expectedActivation]),
    [['consumer-1','same','first'],['consumer-1','same','second']])
  runtime.dispose()
})

test('one coalesced catalog update replaces the old required service or client even when the stamp is unchanged',async()=>{
  const client=activationId=>({name:'client',stamp:'c',activationId,frontend:true,enabled:true})
  const provider=activationId=>({name:'source',stamp:'p',activationId,enabled:true,runtimeService:{provides:{clock:1}}})
  let active='first'
  const mounted=[],requests=[]
  const runtime=createWorkbench({
    load:async()=>({manifest:{permissions:[],requiresServices:{clock:1}}}),report:assert.fail,
    platform:{context:()=>({}),isolate:api=>mounted.push(api),callService:args=>requests.push(args),
      serviceCatalog:async()=>[{name:'clock',stamp:'p',activationId:active,version:1,operations:['read']}]}
  })
  await runtime.sync([client('one'),provider(active)])
  await runtime.sync([client('one'),provider(active)])
  assert.equal(mounted.length,1)
  active='second'
  await runtime.sync([client('one'),provider(active)])
  assert.equal(mounted[0].signal.aborted,true)
  await runtime.sync([client('two'),provider(active)])
  assert.equal(mounted[1].signal.aborted,true)
  assert.equal(mounted.length,3)
  await mounted[2].services.call('clock',1,'read',{})
  assert.deepEqual([requests[0].callerActivation,requests[0].expectedActivation],['two','second'])
  assert.throws(()=>mounted[0].services.call('clock',1,'read',{}))
  runtime.dispose()
})

test('an inspection cannot finish against the next activation of identical bytes',async()=>{
  let api,seen
  const runtime=createWorkbench({
    load:async()=>({manifest:{permissions:[],uses:{clock:1}}}),report:assert.fail,
    platform:{context:()=>({}),isolate:ctx=>{api=ctx},serviceCatalog:async({verify})=>{
      if(verify)seen=verify
      return [{name:'clock',version:1,stamp:'p',operations:['read'],registration:verify?'verified':'declared',
        activationId:verify?'next':'original'}]
    }}
  })
  await runtime.sync([{enabled:true,frontend:true,name:'example',stamp:'e',activationId:'one'}])
  await assert.rejects(api.services.discover('clock',1),/重新发现/)
  assert.equal(seen.activationId,'original')
  runtime.dispose()
})

test('required operations use the authorized subset before mounting and retry on provider change',async()=>{
  const errors=[],mounted=[]
  const client={name:'client',stamp:'c',frontend:true,enabled:true}
  const service=stamp=>({name:'service',stamp,enabled:true,runtimeService:{provides:{clock:1}}})
  let stamp='one',lookups=0
  const sdk=createWorkbench({
    load:async()=>({manifest:{permissions:[],requiresServices:{clock:1},requiredOperations:{clock:['read','stop']}}}),
    report:e=>errors.push(e.message),
    platform:{context:()=>({}),isolate:async ctx=>mounted.push(ctx.id),serviceCatalog:async()=>{
      lookups++
      return [{name:'clock',stamp,version:1,operations:stamp==='one'?['read']:['read','stop']}]
    }}
  })
  await sdk.sync([client,service(stamp)])
  await sdk.sync([client,service(stamp)])
  assert.equal(lookups,1)
  assert.deepEqual(mounted,[])
  assert.equal(errors.length,1)
  assert.match(errors[0],/clock.*stop/)
  stamp='two'
  await sdk.sync([client,service(stamp)])
  assert.deepEqual(mounted,['client'])
  sdk.dispose()
})

test('an installed declaration is inspected before the workspace mounts',async()=>{
  const client={name:'client',stamp:'c',frontend:true,enabled:true}
  const provider={name:'clock',stamp:'p',enabled:true,runtimeService:{provides:{clock:1}}}
  const list={stamp:'p',name:'clock',version:1,contractId:'clock/v1'}
  const events=[]
  let ctx
  const sdk=createWorkbench({
    load:async()=>({manifest:{permissions:[],requiresServices:{clock:1},requiredOperations:{clock:['read']}}}),
    report:assert.fail,
    platform:{context:()=>({}),isolate:api=>{ctx=api;events.push('mounted')},serviceCatalog:async args=>{
      if(!args.verify){
        events.push('catalog')
        return [{...list,registration:'declared',operations:['read','extra']}]
      }
      assert.deepEqual(args.verify,{service:'clock',stamp:'p'})
      events.push('inspected')
      return [{...list,registration:'verified',operations:['read']}]
    }}
  })
  await sdk.sync([client,provider])
  assert.deepEqual(events,['catalog','inspected','mounted'])
  const clock=await ctx.services.discover('clock',1)
  assert.equal(clock.registration,'verified')
  assert.equal(clock.contractId,'clock/v1')
  assert.equal(clock.supports('extra'),false)
  sdk.dispose()
})
