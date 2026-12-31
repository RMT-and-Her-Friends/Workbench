import test from 'node:test'
import assert from 'node:assert/strict'
import {updateServiceContracts,serviceContract,canSubscribe} from '../../sdk/platform/service-contracts.js'
import {createWorkbench} from '../../sdk/platform/workbench-sdk.js'
import {dependentWorkspaces} from '../../sdk/platform/lifecycle.js'

const reference={publisher:'sample.lab',contractId:'meter'}
const grants=['meter.read']
const source=(name,version=1,write=true)=>({
  name,stamp:name+'-revision',activationId:name+'-active',enabled:true,
  runtimeService:{provides:{meter:version},contract:{...reference,requires:grants,
    operations:{publish:{write,timeout:write?8500:1200}}}}
})
const north=source('north'),south=source('south',1,false),east=source('east',2)
const choice=p=>({plugin:p.name,stamp:p.stamp})
const pin=p=>({version:p.runtimeService.provides.meter,expectedProvider:p.stamp,expectedActivation:p.activationId})
const clients=[north,south].map((p,i)=>({
  name:i?'right':'left',stamp:'ui-'+i,activationId:'ui-on-'+i,enabled:true,frontend:true,
  serviceBindings:{meter:choice(p)}
}))
const manifest={permissions:[],requiresServices:{meter:1},servicePermissions:{meter:grants},serviceContracts:{meter:reference}}

test('exact bindings separate transport policies, event grants, major versions and legacy names',()=>{
  const legacy=source('old',1,false)
  delete legacy.runtimeService.contract.publisher
  const contract=p=>serviceContract('meter','publish',pin(p))
  updateServiceContracts([north,south,east])
  assert.equal(canSubscribe('meter',1,grants),false)
  assert.equal(canSubscribe('meter',1,grants,north.stamp,north.activationId),true)
  assert.equal(canSubscribe('meter',2,grants,north.stamp,north.activationId),false)
  assert.equal(canSubscribe('meter',1,grants,north.stamp,south.activationId),false)
  assert.equal(canSubscribe('meter',1,[],north.stamp,north.activationId),false)
  assert.deepEqual(contract(north),{write:true,timeout:8500})
  assert.deepEqual(contract(south),{write:false,timeout:1200})
  assert.deepEqual(contract(east),{write:true,timeout:8500})
  updateServiceContracts([south,legacy,north,east])
  assert.deepEqual(serviceContract('meter','publish',{version:1}),{write:false,timeout:1200})
  assert.deepEqual(contract(north),{write:true,timeout:8500})
  updateServiceContracts([north,north])
  assert.equal(canSubscribe('meter',1,grants,north.stamp,north.activationId),false)
  updateServiceContracts([])
})

test('two implementations keep separate calls, events, dependencies and live workspaces across reloads',async()=>{
  const attached=[],detached=[],listeners=[],calls=[],heard=[],issues=[]
  let providers=[north,south,east]
  const live=new Map(clients.map((c,i)=>[c.name,{requires:{meter:1},required:new Map([['meter',providers[i]]])}]))
  assert.deepEqual(dependentWorkspaces(live,north),['left'])
  assert.deepEqual(dependentWorkspaces(live,east),[])
  const host=createWorkbench({
    report:e=>issues.push(e.message),load:async()=>({manifest}),
    platform:{
      context:()=>({}),isolate:ctx=>{
        attached.push(ctx)
        ctx.signal.addEventListener('abort',()=>detached.push(ctx.id))
        ctx.services.subscribe('meter',1,'reading',data=>heard.push([ctx.id,data]))
      },
      canSubscribe,watchService:(topic,fn,signal)=>listeners.push({fn,signal}),
      callService:req=>calls.push([req.caller,req.expectedProvider,req.expectedActivation]),
      serviceCatalog:async req=>providers.filter(p=>p.name===(req.caller==='left'?'north':'south')).map(p=>({
        ...reference,name:'meter',plugin:p.name,version:1,stamp:p.stamp,activationId:p.activationId,
        registration:'verified',operations:['publish']
      }))
    }
  })
  const sync=async()=>{
    const catalog=[...clients,...providers]
    updateServiceContracts(catalog)
    await host.sync(catalog)
  }
  try{
    await sync()
    providers.reverse()
    await sync()
    assert.deepEqual(issues,[])
    assert.equal(attached.length,2)
    assert.deepEqual(detached,[])
    for(const ctx of attached)await ctx.services.call('meter',1,'publish',{})
    assert.deepEqual(calls.sort(),[['left',north.stamp,north.activationId],['right',south.stamp,south.activationId]])
    for(const p of providers)for(const {fn} of listeners)fn(p.name,p.stamp,p.activationId)
    assert.deepEqual(heard.sort(),[['left','north'],['right','south']])
    providers=[south,east]
    await sync()
    await sync()
    assert.deepEqual(detached,['left'])
    assert.equal(attached.length,2)
    providers.push({...north,stamp:'upgrade'})
    await sync()
    assert.equal(attached.length,2)
    providers=[south,{...north,activationId:'north-back'}]
    await sync()
    assert.equal(attached.length,3)
    assert.equal(attached[2].id,'left')
    assert.equal(listeners.filter(it=>!it.signal.aborted).length,2)
  } finally {host.dispose();updateServiceContracts([])}
})

test('optional discovery cannot borrow a same-name service or tool source, even when the selected one is absent',async()=>{
  const old=source('legacy')
  delete old.runtimeService.contract.publisher
  const optional={...manifest,requiresServices:{},uses:{meter:1},permissions:['tools.catalog']}
  const provider=p=>({...reference,name:'meter',plugin:p.name,version:1,stamp:p.stamp,
    activationId:p.activationId,registration:'verified',operations:['publish'],
    toolSources:{interactive:'source-for-'+p.name}})
  let ctx,reported=provider(north)
  const issues=[],calls=[]
  const host=createWorkbench({
    report:e=>issues.push(e.message),load:async()=>({manifest:optional}),
    platform:{
      context:()=>({}),isolate:c=>{ctx=c},canSubscribe,
      serviceCatalog:async()=>[reported],callService:async r=>calls.push(r.expectedProvider)
    }
  })
  const sync=async sources=>{
    const catalog=[clients[0],...sources]
    updateServiceContracts(catalog)
    await host.sync(catalog)
  }
  try{
    await sync([old,south,north])
    const api=ctx.services
    const selected=await api.discover('meter',1)
    assert.equal(selected.providerName,'north')
    assert.equal(selected.publisher,'sample.lab')
    assert.ok(Object.isFrozen(selected.toolSources))
    reported.toolSources.interactive='changed'
    assert.deepEqual(selected.toolSources,{interactive:'source-for-north'})
    for(const wrong of [provider(south),{...provider(old),publisher:undefined},{...provider(north),publisher:'other.lab'}]){
      reported=wrong
      assert.equal(await api.discover('meter',1),undefined)
    }
    await sync([old,south])
    assert.equal(ctx.services,api)
    reported=provider(north)
    assert.equal(await api.discover('meter',1),undefined)
    await assert.rejects(async()=>selected.call('publish',{}))
    assert.deepEqual(calls,[])
    assert.deepEqual(issues,[])
  }finally{host.dispose();updateServiceContracts([])}
})

test('shared packages use the exact method and event policy of the named channel',()=>{
  const shared=source('instruments')
  const first=shared.runtimeService.contract
  const second={publisher:'sample.lab',contractId:'log',requires:['log.read'],operations:{publish:{timeout:400}}}
  shared.runtimeService={provides:{meter:1,log:2},channels:{meter:{contract:first},log:{contract:second}}}
  updateServiceContracts([shared])
  try{
    const selected=pin(shared)
    assert.deepEqual(serviceContract('meter','publish',selected),{write:true,timeout:8500})
    assert.deepEqual(serviceContract('log','publish',{...selected,version:2}),{write:false,timeout:400})
    assert.equal(canSubscribe('meter',1,grants,shared.stamp,shared.activationId,reference),true)
    assert.equal(canSubscribe('log',2,grants,shared.stamp,shared.activationId,second),false)
    assert.equal(canSubscribe('log',2,['log.read'],shared.stamp,shared.activationId,second),true)
    assert.equal(canSubscribe('log',2,['log.read'],shared.stamp,shared.activationId,reference),false)
  }finally{updateServiceContracts([])}
})
