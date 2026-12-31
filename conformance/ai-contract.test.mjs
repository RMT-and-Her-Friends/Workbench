import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {createWorkbench} from '../sdk/platform/workbench-sdk.js'
import {canSubscribe,serviceContract,updateServiceContracts} from '../sdk/platform/service-contracts.js'
import {openAssistant} from '../packs/macro/assistance-service.js'

const manifest=name=>JSON.parse(readFileSync(new URL('../packs/'+name+'/plugin.json',import.meta.url),'utf8'))
  .extensions['local.rmt.workbench']
const service=manifest('ai-service').runtimeService
const {operations}=service.contract
const required=Object.keys(operations).filter(key=>!operations[key].optional)
const client={name:'sample-notebook',stamp:'notebook-revision',frontend:true,enabled:true}

// Simulate only discovery and transport. Activation, version checks, optional
// method lookup and event subscriptions use the public workspace runtime.
function notebook(t,{grants=['ai.agent','ai.sessions','ai.models'],must=['read','stop']}={}){
  const calls=[],errors=[],listeners=new Map()
  let ctx,advertised,selected
  const sdk=createWorkbench({
    load:async()=>({manifest:{permissions:[],requiresServices:{ai:1},
      requiredOperations:{ai:must},servicePermissions:{ai:grants}}}),
    report:error=>errors.push(error.message),
    platform:{
      context:()=>({}),isolate:api=>{ctx=api},canSubscribe,
      watchService(topic,listener,signal){
        listeners.set(topic,listener)
        signal.addEventListener('abort',()=>listeners.delete(topic),{once:true})
      },
      async serviceCatalog({caller,stamp,verify}){
        assert.equal(caller,client.name)
        assert.equal(stamp,client.stamp)
        if(verify)assert.deepEqual(verify,{service:'ai',stamp:selected.stamp})
        return [{name:'ai',version:1,stamp:selected.stamp,contractId:service.contract.contractId,
          registration:verify?'verified':'declared',
          operations:verify?advertised:Object.keys(operations)}]
      },
      async callService(request){
        assert.equal(request.service,'ai')
        assert.equal(request.version,1)
        assert.equal(request.expectedProvider,selected.stamp)
        assert.ok(advertised.includes(request.operation),'unavailable operation dispatched')
        calls.push(request)
        if(request.operation==='search')return ['document']
        return null
      }
    }
  })
  t.after(()=>{sdk.dispose();updateServiceContracts([])})
  return {
    calls,errors,
    async install(stamp,methods){
      selected={name:'alternative-provider',enabled:true,stamp,runtimeService:service}
      advertised=methods
      updateServiceContracts([selected])
      await sdk.sync([client,selected])
      return ctx
    },
    publish(topic,origin,data){listeners.get('ai.'+topic)?.(data,origin)}
  }
}

test('the required v1 contract matches the chat consumer and preserves write uncertainty',()=>{
  const frontend=manifest('chat').frontend
  const current=[...required.filter(name=>name!=='put'),'rename']
  assert.deepEqual([...frontend.requiredOperations.ai].sort(),current.sort())
  assert.equal(operations.rename.optional,true)
  assert.ok(!('messages' in operations.rename.params.properties))
  assert.equal(operations.generate.params.properties.serviceWrites.type,'boolean')
  assert.equal(service.provides.ai,frontend.requiresServices.ai)
  for(const name of current){
    for(const grant of operations[name].requires??[])
      assert.ok(frontend.servicePermissions.ai.includes(grant),name+' needs '+grant)
  }
  assert.equal(operations.writeStatus.receipt,'status')
  updateServiceContracts([{enabled:true,runtimeService:service}])
  try{
    for(const name of ['generate','revoke','put','rename','delete','configure'])assert.equal(serviceContract('ai',name).write,true)
    for(const name of ['prepare','streams','writeStatus','stop'])assert.equal(serviceContract('ai',name).write,false)
  }finally{updateServiceContracts([])}
})

test('independent consumer waits for required stop but accepts a provider without optional assistance or open',async t=>{
  const app=notebook(t)
  assert.equal(await app.install('incomplete',required.filter(key=>key!=='stop')),undefined)
  assert.match(app.errors[0],/ai.*stop/)
  const ctx=await app.install('core-only',required)
  const api=await ctx.services.discover('ai',1)
  assert.equal(api.registration,'verified')
  assert.equal(api.supports('open'),false)
  assert.equal(api.supports('complete'),false)
  assert.equal(api.supports('writeStatus'),true)
  const oldResults=await api.call('search',{query:'question'})
  assert.deepEqual(oldResults,['document'])
  await api.call('stop',{id:'job'})
  assert.deepEqual(app.calls.map(r=>r.operation),['search','stop'])
})

test('provider replacement detaches old events before another client resumes a matching job ID',async t=>{
  const app=notebook(t)
  const ctx=await app.install('original',required)
  const first=await ctx.services.discover('ai',1)
  const seen=[]
  first.on('delta',data=>seen.push(data.text))
  app.publish('delta','original',{id:'same',text:'first'})
  const replacement=await app.install('replacement',required)
  const next=await replacement.services.discover('ai',1)
  assert.equal(next.provider,'replacement')
  assert.throws(()=>first.call('stop',{id:'same'}))
  next.on('delta',data=>seen.push(data.text))
  app.publish('delta','original',{id:'same',text:'late'})
  app.publish('delta','replacement',{id:'same',text:'new'})
  assert.deepEqual(seen,['first','new'])
  assert.deepEqual(app.calls,[])
})

test('text-only clients cannot receive current macro requests or generation events',async t=>{
  const text=['assistance','complete','cancelComplete']
  const app=notebook(t,{grants:['model.assistance'],must:text})
  const ctx=await app.install('text-only',text)
  const api=await ctx.services.discover('ai',1)
  assert.throws(()=>api.on('delta',assert.fail),/未授权/)
  for(const action of ['edit','organize','repair'])await assert.rejects(openAssistant(ctx.services,action))
  assert.deepEqual(app.calls,[])
})

test('the AI service does not advertise the retired domain-specific methods',()=>{
  for(const op of ['macroEditor','editMacro','cancelEditMacro','organizers','organize','cancelOrganize',
    'repairers','repair','repairScene','cancelRepair'])assert.ok(!Object.hasOwn(operations,op),op)
})
