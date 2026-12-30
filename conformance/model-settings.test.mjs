import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {openConnections,affected,validateDraft} from '../packs/model-settings/connections.js'

const read=dir=>JSON.parse(readFileSync(new URL('../packs/'+dir+'/plugin.json',import.meta.url))).extensions['local.rmt.workbench']
const profile={id:randomUUID(),label:'测试',base:'http://127.0.0.1:8123/v1',enabled:true,
  models:[{name:'basic',images:false,tools:false},{name:'vision',images:true,tools:true}],defaultModel:'basic'}
const draft=()=>({profile:structuredClone(profile),primary:true,credential:{mode:'keep'}})
test('the settings surface has management access but no inference or execution privileges',()=>{
  const ui=read('model-settings').frontend,svc=read('model-service').runtimeService
  assert.deepEqual(ui.permissions,['storage'])
  assert.deepEqual(ui.servicePermissions,{model:['model.manage']})
  assert.equal(ui.commands[0].settings,true)
  assert.deepEqual(ui.serviceContracts.model,{publisher:svc.contract.publisher,contractId:svc.contract.contractId})
  assert.deepEqual(svc.provides,{model:1})
  assert.equal(svc.inputs,undefined)
  assert.equal(svc.taskSource,undefined)
  for(const [name,rule] of Object.entries(svc.contract.operations)){
    assert.ok(rule.params&&rule.result)
    const manage=['connections','activity','saveConnection','removeConnection','writeStatus'].includes(name)
    assert.deepEqual(rule.requires??svc.contract.requires,manage?['model.manage']:['model.infer'])
  }
})
test('review exactly the affected models and refuse to reuse a credential at another endpoint',()=>{
  const active=[{model:'basic',token:'a'},{model:'vision',token:'b'}]
  const change=draft()
  change.profile.label='新名称'
  change.profile.defaultModel='vision'
  change.primary=false
  assert.deepEqual(affected(active,profile,change,true),[])
  change.profile.models[1].images=false
  assert.deepEqual(affected(active,profile,change,true),[active[1]])
  change.credential={mode:'replace',value:'test'}
  assert.deepEqual(affected(active,profile,change,true),active)
  change.credential={mode:'keep'}
  change.profile.base='https://example.invalid/v1'
  assert.throws(()=>validateDraft(change,profile),/地址/)
  assert.deepEqual(affected(active,profile,null,true),active)
  change.credential={mode:'none'}
  for(const base of ['http://127.1','http://2130706433','http://127.0.0.1:0','https://x:pwd@site','https://site/?']){
    assert.throws(()=>validateDraft({...change,profile:{...profile,base}},profile))
  }
  assert.doesNotThrow(()=>validateDraft(change,profile))
  change.profile.models[1].name='basic'
  assert.throws(()=>validateDraft(change,profile),/模型/)
})
function fixture(){
  const log=new Map(),queries=[],writes=[],stored=[]
  let result={state:'unknown'}
  const storage={get:k=>log.get(k),set(k,v){stored.push(structuredClone(v));log.set(k,v)},delete:k=>log.delete(k)}
  const load=(providerName='provider',store='root')=>openConnections({providerName,supports:()=>true,
    async call(method,p){
      if(method==='connections')return {connections:[],primary:null,revision:'base',store}
      if(method==='writeStatus'){queries.push(p);return result}
      writes.push(p)
      throw Object.assign(Error('remote body'),{code:'writeUnknown'})
    }},storage,randomUUID)
  return {load,log,queries,writes,stored,reply:value=>{result=value}}
}
test('a lost save leaves only the receipt on the original provider and never resends',async()=>{
  const f=fixture(),a=await f.load(),change=draft()
  change.credential={mode:'replace',value:'sample-secret'}
  assert.equal((await a.write(change,[])).state,'unknown')
  assert.equal(f.log.size,1)
  assert.doesNotMatch(JSON.stringify(f.stored),/sample-secret|127\.0\.0\.1|profile|credential/)
  assert.equal(f.writes.length,1)
  assert.equal(f.queries.length,1)
  const other=await f.load('second')
  assert.equal(other.pending(),null)
  await other.write(change,[])
  assert.equal(f.log.size,2)
  await other.acknowledge(other.pending())
  assert.equal((await f.load('provider','other')).pending(),null)
  assert.equal(f.queries.length,2)
  const same=await f.load()
  assert.ok(same.pending())
  await assert.rejects(same.write(change,[]),/核对/)
  f.reply({state:'committed',method:'save',object:'connections',baseRevision:'base',current:false})
  assert.equal((await same.check()).state,'committed')
  assert.deepEqual(f.queries[2],{operationId:f.writes[0].operationId})
  assert.equal(f.log.size,0)
  assert.equal(f.writes.length,2)
})
test('a receipt of a different method or base cannot confirm a destructive edit',async()=>{
  const f=fixture(),a=await f.load()
  await a.write({id:profile.id},[{token:'one'}])
  assert.deepEqual(f.writes[0].stop,['one'])
  for(const [method,baseRevision] of [['save','base'],['remove','another']]){
    f.reply({state:'committed',method,object:'connections',baseRevision,current:true})
    assert.equal((await a.check()).state,'unknown')
    assert.ok(a.pending())
  }
  f.reply({state:'failed',code:'activityChanged'})
  assert.equal((await a.check()).code,'activityChanged')
  assert.equal(f.log.size,0)
  assert.equal(f.writes.length,1)
})
