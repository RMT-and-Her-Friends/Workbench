import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {createWorkbench} from '../../sdk/platform/workbench-sdk.js'
import {contractDigest} from '../../sdk/service.mjs'
import {bundleFingerprint,checkContracts,checkRelease,compareRelease,recordDelivered} from '../../tools/check-release-versions.mjs'
import {difference,minimumVersion} from '../../tools/release/contract-diff.mjs'
import {assessContracts,publicContract,report} from '../../tools/release/release-contracts.mjs'

const read=file=>readFileSync(new URL('../../'+file,import.meta.url),'utf8')
const sample=(version,hash,bundled=true)=>({version,sha256:hash.repeat(64),bundled})
const request={type:'object',properties:{key:{type:'string'}},required:['key']}
const result={type:'object',properties:{value:{type:'number'}},required:['value']}
const required={read:{params:request,result},stop:{}}
const service=(operations=required,version=1)=>({runtimeService:{api:1,provides:{clock:version},
  permissions:[],contract:{requires:['time.read'],contractId:'clock/v'+version,operations}}})
const client={api:1,permissions:[],requiresServices:{clock:1},
  servicePermissions:{clock:['time.read']},requiredOperations:{clock:['read','stop']}}
const baseline={
  clock:{...sample('1.4.2','a'),contract:publicContract(service())},
  client:{...sample('2.0.0','b'),contract:publicContract({frontend:client})},
  optional:{...sample('1.0.0','c',false),contract:publicContract({frontend:{api:1,uses:{clock:1}}})}
}
function classify(extension,version,options={}){
  const current=new Map([['clock',sample(version,'f')],['client',baseline.client],['optional',baseline.optional]])
  const contracts=new Map([['clock',publicContract(extension)],['client',baseline.client.contract],
    ['optional',baseline.optional.contract]])
  return assessContracts(current,baseline,contracts,options)
}
async function runOldClient(operations){
  const errors=[],opened=[],calls=[]
  const sdk=createWorkbench({load:async()=>({manifest:client}),report:e=>errors.push(e.message),platform:{
    context:()=>({}),serviceCatalog:async()=>[{name:'clock',version:1,stamp:'p',registration:'verified',operations}],
    callService:req=>{calls.push(req.operation);return {value:12}},
    isolate:async ctx=>{
      const handle=await ctx.services.discover('clock',1)
      opened.push(handle.supports('zones'))
      await handle.call('read',{key:'UTC'})
    }
  }})
  await sdk.sync([{name:'client',stamp:'c',enabled:true,frontend:true},
    {name:'clock',stamp:'p',enabled:true,runtimeService:{provides:{clock:1}}}])
  sdk.dispose()
  return {errors,opened,calls}
}

test('1.4.2 calibration and actual SDK activation agree for internal fix, optional addition and required removal',async()=>{
  for(const [ops,to,level,support] of [[required,'1.4.3','patch',false],
    [{...required,zones:{optional:true}},'1.5.0','minor',true],[{read:required.read},'2.0.0','major',undefined]]){
    const rows=classify(service(ops),'1.4.3')
    assert.equal(rows.length,1)
    const [row]=rows
    assert.equal(row.level,level)
    assert.equal(row.minimum,to)
    assert.deepEqual(row.consumers.map(c=>c.name),['client','optional'])
    assert.match(row.consumers[0].links.join(','),/read\/stop/)
    assert.match(row.consumers[1].links.join(','),/可选/)
    const runtime=await runOldClient(Object.keys(ops))
    assert.doesNotThrow(()=>checkContracts(rows,'report-only'))
    if(level==='major'){
      assert.throws(()=>checkContracts(rows,'enforce'),/最低版本 2\.0\.0/)
      assert.deepEqual(runtime.opened,[])
      assert.deepEqual(runtime.calls,[])
      assert.match(runtime.errors[0],/stop/)
    }else{
      checkContracts(rows,'enforce')
      assert.deepEqual(runtime,{opened:[support],errors:[],calls:['read']})
    }
  }
})

test('a package major alone does not authorize a service break, even in a coordinated checkout',()=>{
  const impacts={clock:{from:'1.4.2',version:'2.0.0',level:'major',reason:'移除停止操作',
    migration:'旧工作区使用 v1，迁移到支持 v2 的工作区后再升级。'}}
  const ops={read:required.read}
  const stale=classify(service(ops),'2.0.0',{impacts})
  assert.throws(()=>checkContracts(stale,'enforce'),/provides.clock v1/)
  const unreviewed=classify(service(ops,2),'2.0.0')
  assert.throws(()=>checkContracts(unreviewed,'enforce'),/迁移/)
  const next=classify(service(ops,2),'2.0.0',{impacts})
  checkContracts(next,'enforce')
  const lines=[]
  report(next,line=>lines.push(line))
  for(const text of ['clock','1.4.2','2.0.0','删除 methods.stop','client','可选','旧工作区','v2'])
    assert.ok(lines.join('\n').includes(text),text)
})

test('a guaranteed handler becoming optional can strand existing consumers even when the method name stays',async()=>{
  const optional=service({...required,stop:{optional:true}})
  const rows=classify(optional,'1.5.0')
  assert.equal(rows[0].minimum,'2.0.0')
  assert.ok(rows[0].reasons.some(v=>v.includes('methods.stop')))
  assert.throws(()=>checkContracts(rows,'enforce'),/provides.clock v1/)
  const {calls,errors}=await runOldClient(['read'])
  assert.deepEqual(calls,[])
  assert.match(errors[0],/stop/)
  assert.equal(difference(publicContract(optional),baseline.clock.contract).level,'minor')
  const legacy=service()
  delete legacy.runtimeService.contract.contractId
  const uncertain=difference(publicContract(legacy),publicContract(optional))
  assert.equal(uncertain.level,'patch')
  assert.ok(uncertain.reviews.some(v=>v.includes('methods.stop')))
})

test('narrower input, weaker return guarantees and wider output enums are breaking',()=>{
  const diff=rule=>classify(service({...required,read:rule}),'1.5.0')[0]
  const params={...request,properties:{...request.properties,limit:{type:'number'}},required:['limit','key']}
  assert.equal(diff({params,result}).level,'major')
  assert.equal(diff({params:{...params,required:['key']},result}).level,'minor')
  assert.equal(diff({params:request,result:{...result,required:[]}}).level,'major')
  assert.equal(diff({params:request,result:{...result,properties:{value:{type:'integer'}}}}).level,'minor')
  const type=values=>({type:'string',enum:values})
  for(const [field,level] of [['params','minor'],['result','major']]){
    const snapshot=items=>publicContract(service({read:{[field]:type(items)}}))
    const a=snapshot(['one']),b=snapshot(['one','two'])
    assert.equal(difference(a,b).level,level)
    assert.equal(difference(b,a).level,level==='minor'?'major':'minor')
  }
  assert.equal(diff({result}).level,'patch')
  assert.ok(diff({result}).reviews.some(v=>v.includes('覆盖')))
})

test('normalization disregards labels, representation, field and set order but keeps tuples, receipts and startup requirements',()=>{
  const first=service({read:{write:true,params:{type:'object',properties:{a:{type:'number'},b:{type:'boolean'}},required:['a','b']}},
    status:{receipt:'status'}})
  first.requires={host:'>=0.9.8, <1.0.0',capabilities:['first','second'],platform:{optionalDesktop:['one','two']}}
  const contract=first.runtimeService.contract
  contract.startup={afterDiscovery:true,requiredTools:{clock:[
    {plugin:'a',server:'clock',rawName:'utc'},{plugin:'b',server:'clock',rawName:'now'}]}}
  const second=structuredClone(first)
  second.requires.host='<1.0.0,>= 0.9.8'
  second.requires.capabilities.reverse()
  second.requires.platform.optionalDesktop.reverse()
  const next=second.runtimeService.contract
  next.operations.read.itemLabel='展示文案'
  next.operations.read.params.required.reverse()
  next.operations.read.params.properties={b:{type:'boolean'},a:{type:'number'}}
  next.startup.requiredTools.clock.reverse()
  assert.deepEqual(publicContract(first),publicContract(second))
  assert.equal(publicContract(first).registrationDigest,contractDigest(next))
  delete next.operations.status.receipt
  next.startup.afterDiscovery=false
  const delta=difference(publicContract(first),publicContract(second))
  assert.ok(delta.reviews.some(v=>v.includes('status')))
  assert.ok(delta.reviews.some(v=>v.includes('启动')))
  const tuple=items=>publicContract(service({read:{result:{type:'array',items}}}))
  assert.notDeepEqual(tuple(['a','b']),tuple(['b','a']))
})

test('host SemVer has no 0.9.x exception and permission or host narrowing requires review',()=>{
  assert.equal(minimumVersion('0.9.8','minor'),'0.10.0')
  assert.equal(minimumVersion('0.9.8','major'),'1.0.0')
  assert.equal(minimumVersion('1.4.3-rc.1','patch'),'1.4.3')
  const before=publicContract({requires:{host:'>=0.9.7'}})
  const after=publicContract({requires:{host:'>=0.10.0',capabilities:['hardware']},
    frontend:{api:1,permissions:['clipboard.write']}})
  const {reviews}=difference(before,after)
  for(const key of ['clipboard.write','hardware','>=0.9.7','>=0.10.0'])assert.ok(reviews.join(' ').includes(key))
  const host='rmt-workbench'
  const original={...sample('0.9.8','a'),contract:publicContract({},{api:{workbench:3},capabilities:['stable']})}
  const next=publicContract({},{api:{workbench:3},capabilities:[]})
  const rows=assessContracts(new Map([[host,sample('0.10.0','b')]]),{[host]:original},new Map([[host,next]]))
  assert.equal(rows[0].minimum,'1.0.0')
  assert.throws(()=>checkContracts(rows,'enforce'),/最低版本 1\.0\.0/)
})

test('a historical source reference is advisory and only comparable when both ledger identifiers match',()=>{
  const old=sample('1.4.2','a'), ledger={clock:old}
  const current=new Map([['clock',sample('1.4.3','b')]])
  const contracts=new Map([['clock',publicContract(service({stop:{}}))]])
  for(const [ref,origin] of [[baseline.clock,'source'],[{...baseline.clock,sha256:'0'.repeat(64)},'unknown'],
    [{...baseline.clock,version:'1.4.1'},'unknown'],[undefined,'unknown']]){
    const rows=assessContracts(current,ledger,contracts,{reference:{commit:'example',packages:{clock:ref}}})
    assert.equal(rows[0].evidence,origin)
    assert.equal(rows[0].minimum,origin==='source'?'2.0.0':null)
    assert.ok(rows[0].gaps.length)
    checkContracts(rows,'enforce')
  }
  assert.throws(()=>compareRelease(new Map([['clock',sample('1.4.2','b')]]),ledger),/已变更/)
})

test('current bundle, individual packages and report-only mode leave actual delivery history untouched',()=>{
  const file='tools/release/release-baseline.json', ledger=read(file)
  const all=checkRelease(), one=checkRelease({only:'rmt-macro'}), bundle=checkRelease({bundle:true})
  assert.ok(all.rows.every(r=>all.changes.includes(r.name)))
  assert.ok(one.rows.every(r=>r.name==='rmt-macro'))
  assert.ok(bundle.rows.every(r=>all.current.get(r.name).bundled))
  assert.equal(all.current.size,all.contracts.size)
  const api=JSON.parse(read('src/platform/host.json')).api
  assert.deepEqual(all.contracts.get('rmt-workbench').api,api)
  assert.ok(!all.contracts.has('rmt-ai-service'))
  for(const id of ['rmt-macro-service']){
    const manifest=JSON.parse(read('packs/'+id.slice(4)+'/plugin.json'))
    assert.equal(all.contracts.get(id).registrationDigest,contractDigest(manifest.extensions['local.rmt.workbench'].runtimeService.contract))
  }
  checkContracts(all.rows,'report-only')
  assert.equal(read(file),ledger)
})

test('explicit delivery records its scope, fills missing snapshots and preserves prior evidence and the independent bundle',()=>{
  const host='rmt-workbench'
  const current=new Map([[host,sample('0.10.0','d')],['clock',sample('1.5.0','e')],
    ['client',sample('2.0.0','b')],['optional',sample('1.0.0','c',false)]])
  const contracts=new Map([[host,publicContract({},{api:{workbench:3}})],['clock',publicContract(service())],
    ['client',baseline.client.contract],['optional',baseline.optional.contract]])
  const ledger={schema:1,bundle:'previous bundle',packages:{
    [host]:sample('0.9.8','a'),clock:baseline.clock,client:sample('2.0.0','b'),optional:sample('1.0.0','c',false)}}
  const check=(baseline,options)=>({current,contracts,baseline,changes:compareRelease(current,baseline.packages,
    {...options,previousBundle:baseline.bundle})})
  const publish=(baseline,scope)=>recordDelivered(check(baseline,scope),scope)
  const standalone=publish(ledger,{only:'clock'})
  assert.equal(standalone.packages.clock.version,'1.5.0')
  assert.equal(standalone.bundle,ledger.bundle)
  assert.equal(ledger.packages.clock.version,'1.4.2')
  assert.equal(standalone.packages.client.contract,undefined)
  assert.equal(standalone.packages[host].version,'0.9.8')
  const full=publish(standalone,{bundle:true})
  assert.equal(full.bundle,bundleFingerprint(current))
  assert.deepEqual(full.packages.client.contract,baseline.client.contract)
  assert.equal(full.packages.optional.contract,undefined)
  contracts.set('client',publicContract({frontend:{api:2}}))
  assert.deepEqual(publish(full,{bundle:true}),full)
  assert.deepEqual(publish(full,{only:'optional'}).packages.optional.contract,baseline.optional.contract)
  for(const scope of [{},{only:host},{only:'clock',bundle:true}])
    assert.throws(()=>recordDelivered(check(full,{}),scope),/整包/)
})

test('alternative shapes match Rust and apply directional compatibility to inputs and outputs',()=>{
  const contract={"contractId":"sample/v1","operations":{"lookup":{"result":{"anyOf":[{"type":"object","maxProperties":0},{"type":"string","enum":["yes","no"]},{"type":"null"}]}}}}
  assert.equal(contractDigest(contract),'cbeee998d014a43547fc90e2268aef9a298a8255f9d3f233a174ad6fab542026')
  const shape=contract.operations.lookup.result
  const snapshot=()=>publicContract({runtimeService:{api:1,contract}})
  const original=snapshot()
  shape.anyOf[1].enum.reverse()
  shape.anyOf.reverse()
  assert.deepEqual(snapshot(),original)
  assert.equal(contractDigest(contract),'cbeee998d014a43547fc90e2268aef9a298a8255f9d3f233a174ad6fab542026')
  const compare=(key,from,to)=>difference(publicContract(service({lookup:{[key]:from}})),
    publicContract(service({lookup:{[key]:to}}))).level
  const nullable=value=>({anyOf:[{type:'null'},value]})
  for(const [wider,narrower] of [
    [shape,{type:'null'}],
    [{type:'object'},{type:'object',maxProperties:0}],
    [nullable({type:'object'}),nullable({type:'object',maxProperties:0})],
    [nullable({type:'number'}),nullable({type:'integer'})],
    [nullable({type:'string',enum:['open','closed']}),nullable({type:'string',enum:['open']})],
  ]){
    assert.equal(compare('params',wider,narrower),'major')
    assert.equal(compare('params',narrower,wider),'minor')
    assert.equal(compare('result',wider,narrower),'minor')
    assert.equal(compare('result',narrower,wider),'major')
  }
})

test('skills remain optional for plain calls, but narrowing a mode or changing its tool scope breaks selection',()=>{
  const describe=(modes,scope='interactive',selection='names')=>{
    const skills={toolSet:'available',selection,modes}
    const contract={contractId:'demo/1',toolSets:{available:scope},operations:{read:modes?{skills}:{}}}
    return publicContract({runtimeService:{provides:{guide:1},contract}})
  }
  const plain=describe(null),one=describe(['manual']),both=describe(['manual','automatic'])
  assert.notEqual(one.registrationDigest,plain.registrationDigest)
  assert.equal(difference(plain,one).level,'minor')
  assert.equal(difference(one,both).level,'minor')
  assert.equal(difference(both,one).level,'major')
  assert.equal(difference(one,plain).level,'major')
  assert.equal(difference(one,describe(['manual'],'automation')).level,'major')
  assert.equal(difference(one,describe(['manual'],'interactive','other')).level,'major')
  assert.equal(difference(both,describe(['automatic','manual'])).level,'patch')
})

test('one-shot delegation changes the registration and the binding required by old callers',()=>{
  const docs=JSON.parse(read('tests/fixtures/delegation.json'))
  const runtime=docs.relay.runtimeService
  const original=publicContract(docs.relay)
  assert.equal(original.registrationDigest,'894cd949b4572965a2c553a3478cd601690ae12647435365a245f50f623e73a3')
  const direct=structuredClone(docs.relay)
  delete direct.runtimeService.contract.operations.save.delegation
  assert.notEqual(original.registrationDigest,publicContract(direct).registrationDigest)
  for(const [a,b] of [[direct,docs.relay],[docs.relay,direct]]){
    const change=difference(publicContract(a),publicContract(b))
    assert.equal(change.level,'major')
    assert.deepEqual(change.breaks,['service'])
  }
  const alias=structuredClone(docs.relay)
  alias.runtimeService.contract.toolSets={another:runtime.contract.toolSets.send}
  alias.runtimeService.contract.operations.save.delegation.toolSet='another'
  assert.notEqual(difference(original,publicContract(alias)).level,'major')
  const other=structuredClone(docs.relay)
  other.runtimeService.contract.toolSets.send.tools[0].rawName='replace'
  assert.notEqual(original.registrationDigest,publicContract(other).registrationDigest)
  assert.equal(difference(original,publicContract(other)).level,'major')
  const extra=structuredClone(docs.relay)
  const shape=extra.runtimeService.contract.operations.save.result
  shape.properties.second={type:'string'}
  shape.required.push('second')
  assert.equal(difference(original,publicContract(extra)).level,'major')
  const caller=publicContract(docs['client-a'])
  const change=difference(publicContract(docs['client-b']),caller)
  assert.ok(change.reviews.some(r=>r.includes('toolDelegations')))
  const writer=publicContract(docs.writer)
  assert.equal(difference(writer,publicContract({})).level,'major')
  assert.ok(difference(publicContract({}),writer).reviews.some(r=>r.includes('delegatedOutputs')))
})

test('a breaking change inside a shared provider affects precisely its own contract major',()=>{
  const role=id=>({permissions:[],taskSource:'same',contract:{publisher:'sample.lab',contractId:id,
    requires:['clock.read'],operations:required,events:{tick:result}}})
  const spec={runtimeService:{api:1,provides:{one:1,two:1},channels:{one:role('one'),two:role('two')}}}
  const previous=publicContract(spec)
  const changed=structuredClone(spec)
  changed.runtimeService.channels.two.contract.operations={read:required.read}
  changed.runtimeService.channels.one.permissions=['journal.write']
  const current=publicContract(changed)
  const drift=difference(previous,current)
  assert.equal(drift.level,'major')
  assert.deepEqual(drift.breaks,['service:two'])
  assert.ok(drift.reasons.some(m=>m.includes('two')&&m.includes('stop')))
  assert.ok(drift.reviews.some(m=>m.includes('one')&&m.includes('journal.write')))
  assert.equal(previous.channels.one.registrationDigest,current.channels.one.registrationDigest)
  assert.notEqual(previous.channels.two.registrationDigest,current.channels.two.registrationDigest)
  const before={pair:{...sample('1.0.0','a'),contract:previous}}
  const check=()=>checkContracts(assessContracts(new Map([['pair',sample('2.0.0','b')]]),before,
    new Map([['pair',publicContract(changed)]]),{impacts:{pair:{version:'2.0.0',from:'1.0.0',
      level:'major',reason:'remove operation',migration:'upgrade only the second client'}}}),'enforce')
  assert.throws(check,error=>error.message.includes('provides.two')&&!error.message.includes('provides.one'))
  changed.runtimeService.provides.two=2
  assert.doesNotThrow(check)
  const optIn=structuredClone(spec)
  optIn.runtimeService.channels.two.contract.drain=true
  const draining=publicContract(optIn)
  assert.equal(draining.channels.one.registrationDigest,previous.channels.one.registrationDigest)
  assert.notEqual(draining.channels.two.registrationDigest,previous.channels.two.registrationDigest)
  assert.ok(difference(previous,draining).reviews.some(r=>r.includes('two')&&r.includes('drain')))
  const original=publicContract({runtimeService:{api:1,provides:{one:1},...role('one')}})
  assert.equal(difference(original,previous).level,'minor')
  const other=structuredClone(spec)
  other.runtimeService.channels.one.contract.publisher='unrelated.lab'
  assert.deepEqual(difference(previous,publicContract(other)).breaks,['service:one'])
  const client=publisher=>publicContract({frontend:{api:1,uses:{one:1},
    serviceContracts:{one:{publisher,contractId:'one'}}}})
  assert.ok(difference(client('sample.lab'),client('unrelated.lab')).reviews.length)
})

test('task origin and continuation restrictions participate in contract and service version checks',()=>{
  const surface=(group='export',field='job')=>publicContract({runtimeService:{api:1,provides:{meter:1},
    taskSource:'sample',contract:{contractId:'sample',operations:{
      start:{task:{opens:group}},
      decide:{params:{type:'object',required:['job','other'],properties:{job:{type:'string'},other:{type:'string'}}},
        task:{continues:group,field}}
    }}}})
  const initial=surface()
  for(const changed of [surface('draft'),surface('export','other')]){
    assert.notEqual(changed.registrationDigest,initial.registrationDigest)
    assert.equal(difference(initial,changed).level,'major')
    assert.ok(difference(initial,changed).breaks.includes('service'))
  }
})

test('service clients report changes and affected peers by channel, publisher, contract and version',()=>{
  const clock=service()
  clock.runtimeService.contract.publisher='time.lab'
  const channel=publisher=>({contract:{publisher:'display.lab',contractId:'view',requires:['display.read'],operations:{draw:{}}},
    links:{clock:{publisher,contractId:'clock/v1',version:1,operations:['stop','read'],permissions:['time.read']}}})
  const dashboard={runtimeService:{api:1,provides:{left:1,right:1},channels:{left:channel('time.lab'),right:channel('other.lab')}}}
  const before=publicContract(dashboard)
  const methods=dashboard.runtimeService.channels.left.links.clock.operations
  methods.reverse()
  assert.deepEqual(before,publicContract(dashboard))
  methods.push('resume')
  assert.ok(difference(before,publicContract(dashboard)).reviews.some(m=>m.includes('left')&&m.includes('resume')))
  const published={clock:{...sample('1.0.0','a'),contract:publicContract(clock)},dashboard:{...sample('1.0.0','b'),contract:before}}
  const report=assessContracts(new Map([['clock',sample('1.0.1','c')]]),published,new Map([['clock',publicContract(clock)]]))
  const entry=report.find(v=>v.name==='clock')
  const affected=entry.consumers.find(v=>v.name==='dashboard')
  assert.equal(affected.links.length,1)
  assert.match(affected.links[0],/left.*clock v1.*read.*stop/)
})
