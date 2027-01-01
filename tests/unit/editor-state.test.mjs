import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate as turn} from 'node:timers/promises'
import {editorState,triggerGate} from '../../packs/macro/editor-state.js'

// Exercise the real serialization, timeout, disconnect and late-reply paths.
globalThis.window=new EventTarget()
const {request:send}=await import('../../sdk/platform/protocol.js')
const {updateServiceContracts}=await import('../../sdk/platform/service-contracts.js')
const {readFileSync}=await import('node:fs')
const {runtimeService}=JSON.parse(readFileSync(new URL('../../packs/macro-service/plugin.json',import.meta.url))).extensions['local.rmt.workbench']
updateServiceContracts([{enabled:true,runtimeService}])
const request=(method,params)=>send('services.call',{service:'macro',operation:method.split('.')[1],params})
const reply=({epoch,id},value)=>window.rmtReceive({epoch,id,value})
const reject=({epoch,id},detail)=>window.rmtReceive({epoch,id,error:{code:'failed',detail}})
const committed=revision=>({state:'committed',value:{revision}})

function setup(t){
  t.mock.timers.enable({apis:['setTimeout']})
  const messages=[],errors=[],applied=[]
  window.rmtPost=raw=>{
    if(JSON.parse(raw).method==='services.cancel')return
    const {epoch,id,params:{service,operation,params}}=JSON.parse(raw)
    messages.push({epoch,id,method:service+'.'+operation,params})
  }
  const item={id:'m1',steps:[],triggers:[]}
  const library={items:[item]}
  const editor=editorState({
    request,library:()=>library,uuid:()=>crypto.randomUUID(),onChange(){},
    onSaved:result=>applied.push(result.revision),report:error=>errors.push(error)
  })
  editor.open('before')
  return {editor,item,library,messages,errors,applied}
}

for(const code of ['disconnected','serviceTimeout','writeUnknown']){
  test('a dispatched write keeps its operation ID after '+code,async t=>{
    const {editor,messages}=setup(t)
    editor.changed()
    const pending=editor.persist()
    const [write]=messages
    window.rmtReceive({epoch:write.epoch,id:write.id,error:{code}})
    await turn()
    assert.equal(messages[1]?.method,'macro.writeStatus')
    reply(messages[1],{state:'unknown'})
    assert.equal(await pending,false)
    assert.equal(editor.unknown,true)
    const retry=editor.persist()
    assert.equal(messages[2].method,'macro.writeStatus')
    reply(messages[2],committed('reconciled'))
    assert.equal(await retry,true)
    assert.equal(new Set(messages.map(m=>m.params.operationId)).size,1)
  })
}

test('a rejected write before dispatch does not wait for an impossible receipt',async t=>{
  const {editor,messages}=setup(t)
  editor.changed()
  const pending=editor.persist()
  const [write]=messages
  window.rmtReceive({epoch:write.epoch,id:write.id,error:{code:'notDispatched'}})
  assert.equal(await pending,false)
  assert.equal(editor.unknown,false)
  assert.equal(messages.length,1)
})

test('a lost receipt after restart can be resolved only by a confirmed backup and a fresh read',async t=>{
  const {editor,messages,library}=setup(t)
  editor.changed()
  const saving=editor.persist()
  const [write]=messages
  window.rmtReceive({epoch:write.epoch,id:write.id,error:{code:'disconnected'}})
  await turn()
  reply(messages[1],{state:'unknown'})
  assert.equal(await saving,false)
  const retry=editor.persist()
  assert.equal(messages[2].method,'macro.writeStatus')
  reply(messages[2],{state:'unknown'})
  assert.equal(await retry,false)
  const failed=editor.recover(assert.fail)
  assert.equal(messages[3].method,'macro.backupDraft')
  reply(messages[3],{})
  await assert.rejects(failed,/备份/)
  assert.equal(editor.unknown,true)
  assert.equal(editor.saved,false)
  let active=library
  const recovery=editor.recover(book=>active=book)
  assert.equal(messages[4].method,'macro.backupDraft')
  assert.deepEqual(messages[4].params.library,library)
  reply(messages[4],{id:'recovery-point'})
  await turn()
  assert.equal(messages[5].method,'macro.open')
  const fresh={items:[{id:'on-disk'}]}
  reply(messages[5],{revision:'disk',library:fresh})
  assert.equal(await recovery,'recovery-point')
  assert.deepEqual(active,fresh)
  assert.equal(editor.saved,true)
  assert.equal(editor.unknown,false)
  assert.equal(messages.filter(m=>m.method==='macro.put').length,1)
})

test('a timed-out trigger edit is saved only after confirmation of that operation',async t=>{
  const {editor,item,messages,applied}=setup(t)
  const triggers=[{id:'t1',enabled:true,kind:'startup'}]
  let confirmations=0
  const pending=editor.saveTriggers(item,triggers,10,()=>confirmations++)
  const [write]=messages
  assert.equal(Object.hasOwn(write.params,'automationTicket'),false)
  assert.deepEqual(write.params.library,{items:[{...item,triggers,maxRunSeconds:10}]})
  assert.match(write.params.operationId,/^[a-f0-9-]{36}$/)
  t.mock.timers.tick(runtimeService.contract.operations.put.timeout+500)
  await turn()
  assert.equal(messages[1].method,'macro.writeStatus')
  assert.deepEqual(messages[1].params,{operationId:write.params.operationId})
  reply(write,{revision:'after'})
  assert.equal(editor.saved,false)
  assert.deepEqual(item.triggers,[])
  assert.equal(item.maxRunSeconds,undefined)
  assert.equal(confirmations,0)
  reply(messages[1],committed('after'))
  await pending
  assert.equal(editor.saved,true)
  assert.equal(editor.revision,'after')
  assert.deepEqual(item.triggers,triggers)
  assert.equal(item.maxRunSeconds,10)
  assert.equal(confirmations,1)
  assert.deepEqual(applied,['after'])
})

test('archive authorization travels only on the approved trigger save, never in the library or a later manual save',async t=>{
  const {editor,item,messages}=setup(t)
  const trigger={id:'archive',kind:'interval',seconds:60,enabled:true}
  const ticket=crypto.randomUUID()
  const automatic=editor.saveTriggers(item,[trigger],30,()=>{},1,ticket)
  const [write]=messages
  assert.equal(write.method,'macro.put')
  assert.equal(write.params.automationTicket,ticket)
  assert.deepEqual(write.params.library,{items:[{...item,triggers:[trigger],maxRunSeconds:30,maxInstances:1}]})
  assert.deepEqual(item.triggers,[])
  reply(write,{revision:'enabled'})
  await automatic
  assert.deepEqual(item.triggers,[trigger])
  const disabled={...trigger,enabled:false}
  const manual=editor.saveTriggers(item,[disabled],30,()=>{},1)
  assert.equal(messages[1].params.revision,'enabled')
  assert.equal(Object.hasOwn(messages[1].params,'automationTicket'),false)
  assert.equal(JSON.stringify(messages[1].params.library).includes(ticket),false)
  assert.deepEqual(item.triggers,[trigger])
  reply(messages[1],{revision:'manual'})
  await manual
  assert.deepEqual(item.triggers,[disabled])
})

test('a rejected archive authorization preserves the saved trigger and never leaks into autosave',async t=>{
  const {editor,item,messages}=setup(t)
  const old={id:'archive',kind:'daily',time:'20:00',enabled:true}
  item.triggers=[old]
  const write=editor.saveTriggers(item,[{...old,time:'21:00'}],10,assert.fail,1,crypto.randomUUID())
  reject(messages[0],'请重新核对自动化范围。')
  await assert.rejects(write,/重新核对自动化范围/)
  assert.deepEqual(item.triggers,[old])
  assert.equal(editor.revision,'before')
  editor.changed()
  const save=editor.persist()
  assert.equal(Object.hasOwn(messages[1].params,'automationTicket'),false)
  assert.deepEqual(messages[1].params.library.items[0].triggers,[old])
  reply(messages[1],{revision:'saved'})
  assert.equal(await save,true)
})

for(const method of ['macro.put','macro.restore','macro.importPackage']){
  test(method+' never resubmits an unknown write, even if status queries fail',async t=>{
    const {editor,messages,applied}=setup(t)
    let commits=0
    const pending=editor.stage(method,{},()=>commits++)
    window.rmtDisconnect()
    await turn()
    reject(messages[1],'cannot confirm')
    await assert.rejects(pending,/^Error: 未能确认/)
    assert.equal(editor.unknown,true)
    assert.equal(editor.saved,false)
    await assert.rejects(editor.stage(method,{},()=>commits++),/重新核对/)
    const check=editor.persist()
    assert.equal(editor.confirming,true)
    reply(messages[2],{state:'unknown'})
    assert.equal(await check,false)
    assert.equal(editor.confirming,false)
    assert.equal(commits,0)
    const retry=editor.persist()
    reply(messages[3],committed('confirmed'))
    assert.equal(await retry,true)
    assert.equal(commits,1)
    assert.deepEqual(applied,['confirmed'])
    assert.deepEqual(messages.map(m=>m.method),[method,...Array(3).fill('macro.writeStatus')])
    assert.equal(new Set(messages.map(m=>m.params.operationId)).size,1)
  })
}

test('confirmed rejection leaves an unapplied plan intact and allows a new operation',async t=>{
  const {editor,messages,item}=setup(t)
  const apply=()=>{item.name='new'}
  const pending=editor.stage('macro.put',{},apply)
  window.rmtDisconnect()
  await turn()
  reply(messages[1],{state:'failed',error:'disk full'})
  await assert.rejects(pending,/保存失败。disk full/)
  assert.equal(item.name,undefined)
  assert.equal(editor.revision,'before')
  const retry=editor.stage('macro.put',{},apply)
  assert.notEqual(messages[2].params.operationId,messages[0].params.operationId)
  reply(messages[2],{revision:'after'})
  await retry
  assert.equal(item.name,'new')
})

test('an older restore receipt never replaces a newer draft or reports it saved',async t=>{
  const {editor,item,messages}=setup(t)
  const pending=editor.stage('macro.restore',{},()=>{item.name='from history'})
  window.rmtDisconnect()
  await turn()
  item.name='newer draft'
  editor.changed()
  reply(messages[1],committed('restored'))
  await assert.rejects(pending,/草稿/)
  assert.equal(await editor.persist(),false)
  assert.equal(item.name,'newer draft')
  assert.equal(editor.saved,false)
  assert.equal(editor.conflict,true)
  assert.equal(messages.length,2)
})

test('a competing revision pauses autosaves and must be backed up before reloading',async t=>{
  const {editor,messages,item,library,applied}=setup(t)
  item.steps.push({id:'a'})
  editor.changed(item)
  const save=editor.persist()
  window.rmtReceive({...messages[0],error:{code:'macroConflict'}})
  assert.equal(await save,false)
  assert.equal(editor.conflict,true)
  library.items.push({id:'second'})
  editor.changed()
  t.mock.timers.tick(500)
  assert.equal(messages.length,1)
  const retry=editor.persist()
  assert.equal(messages[1].method,'macro.open')
  assert.deepEqual(messages[1].params,{revisionOnly:true})
  reply(messages[1],{revision:'competing'})
  assert.equal(await retry,false)
  assert.equal(editor.revision,'before')
  const failed=editor.recover(assert.fail)
  assert.equal(messages[2].method,'macro.backupDraft')
  assert.deepEqual(messages[2].params.library,library)
  reject(messages[2],'disk full')
  await assert.rejects(failed,{detail:'disk full'})
  assert.equal(editor.conflict,true)
  const damaged=editor.recover(assert.fail)
  reply(messages[3],{id:'draft.json'})
  await turn()
  assert.equal(messages[4].method,'macro.open')
  reject(messages[4],'unreadable')
  await assert.rejects(damaged,/draft.json.*unreadable/)
  assert.equal(editor.revision,'before')
  const next={items:[{id:'other'}]}
  const recovered=editor.recover(value=>Object.assign(library,value))
  assert.equal(editor.confirming,true)
  assert.equal(await editor.persist(),false)
  reply(messages[5],{id:'draft.json'})
  await turn()
  reply(messages[6],{revision:'competing',library:next})
  await recovered
  assert.deepEqual(library,next)
  assert.deepEqual(applied,['competing'])
  assert.equal(editor.saved,true)
  assert.equal(editor.conflict,false)
  assert.equal(editor.error,'')
  editor.changed(library.items[0])
  const after=editor.persist()
  assert.equal(messages[7].params.revision,'competing')
  assert.deepEqual(messages[7].params.updates,next.items)
  reply(messages[7],{revision:'after'})
  assert.equal(await after,true)
})

test('a failed receipt blocks staged changes until the original revision returns',async t=>{
  const {editor,messages,item}=setup(t)
  const save=editor.saveTriggers(item,[],10,assert.fail)
  window.rmtDisconnect()
  await turn()
  reply(messages[1],{state:'failed',code:'macroConflict',error:'changed'})
  await assert.rejects(save,/保存失败/)
  assert.equal(editor.conflict,true)
  assert.equal(item.maxRunSeconds,undefined)
  const retry=editor.persist()
  reply(messages[2],{revision:'before'})
  assert.equal(await retry,true)
  assert.equal(editor.saved,true)
  assert.equal(messages.length,3)
})

test('a late draft backup never replaces newer local edits',async t=>{
  const {editor,messages,item}=setup(t)
  editor.changed()
  const save=editor.persist()
  window.rmtReceive({...messages[0],error:{code:'macroConflict'}})
  await save
  const recovery=editor.recover(assert.fail)
  reply(messages[1],{id:'draft.json'})
  await turn()
  item.name='newer'
  editor.changed()
  reply(messages[2],{revision:'competing',library:{items:[]}})
  await assert.rejects(recovery,/又有修改/)
  assert.equal(editor.revision,'before')
  assert.equal(editor.conflict,true)
  const retry=editor.persist()
  reply(messages[3],{revision:'before'})
  await turn()
  assert.equal(messages[4].params.revision,'before')
  assert.equal(messages[4].params.library.items[0].name,'newer')
  reply(messages[4],{revision:'after'})
  assert.equal(await retry,true)
})

test('a failed partial save retries the full draft including edits made during the write',async t=>{
  const {editor,messages,item,library}=setup(t)
  editor.changed(item)
  const pending=editor.persist()
  assert.deepEqual(messages[0].params.updates,[item])
  library.items.push({id:'m2'})
  editor.changed()
  reject(messages[0],'not written')
  assert.equal(await pending,false)
  assert.equal(editor.saved,false)
  const retry=editor.persist()
  assert.deepEqual(messages[1].params.library,library)
  assert.equal(messages[1].params.revision,'before')
  reply(messages[1],{revision:'retried'})
  assert.equal(await retry,true)
})

test('closing joins autosave and drains edits made during receipt recovery before returning',async t=>{
  const {editor,messages,item}=setup(t)
  item.steps.push({id:'step'})
  editor.changed(item)
  t.mock.timers.tick(240)
  const closing=editor.persist()
  t.mock.timers.tick(runtimeService.contract.operations.put.timeout+500)
  await turn()
  item.steps[0].name='last edit'
  editor.changed(item)
  reply(messages[1],committed('first'))
  await turn()
  assert.equal(editor.saved,false)
  assert.equal(messages[2].params.revision,'first')
  assert.equal(messages[2].params.updates[0].steps[0].name,'last edit')
  reply(messages[2],{revision:'latest'})
  assert.equal(await closing,true)
  assert.equal(editor.saved,true)
  editor.changed()
  assert.equal(editor.saved,false,'an exit check must see even a debounced edit')
})

test('the trigger gate announces readiness once and follows dirty, dialog and revision transitions',async()=>{
  const calls=[]
  const gate=triggerGate({
    request:async(method,params)=>{calls.push([method,params]);return {hostTriggers:true}},
    report:assert.fail,unsupported:assert.fail
  })
  gate('before',false)
  gate('before',true)
  gate('before',true)
  gate('after',true)
  gate('after',false)
  await turn()
  assert.deepEqual(calls,[
    ['macro.ready',{revision:'before',blocked:false}],
    ['macro.triggerGate',{revision:'before',blocked:true}],
    ['macro.triggerGate',{revision:'after',blocked:true}],
    ['macro.triggerGate',{revision:'after',blocked:false}]
  ])
})

test('a trigger draft blocks its own macro until a global lock takes priority',async()=>{
  const calls=[]
  const gate=triggerGate({
    request:async(method,params)=>{calls.push(params);return {hostTriggers:true}},
    report:assert.fail,unsupported:assert.fail
  })
  gate('r',false)
  gate('r',true,'b')
  gate('r',true,'b')
  gate('r',true,'c')
  gate('r',true)
  gate('r',true,'c')
  gate('r',false)
  await turn()
  assert.deepEqual(calls,[
    {revision:'r',blocked:false},
    {revision:'r',blocked:true,macroId:'b'},
    {revision:'r',blocked:true,macroId:'c'},
    {revision:'r',blocked:true},
    {revision:'r',blocked:true,macroId:'c'},
    {revision:'r',blocked:false}
  ])
})

test('a readiness retry suppresses all startup actions before restoring a draft gate',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const messages=[]
  window.rmtPost=raw=>{
    const {epoch,id,params:{service,operation,params}}=JSON.parse(raw)
    messages.push({epoch,id,method:service+'.'+operation,params})
  }
  const gate=triggerGate({request,report(){},unsupported:assert.fail})
  gate('r',true,'b')
  window.rmtReceive({...messages[0],error:{code:'stateBusy'}})
  await turn()
  t.mock.timers.tick(250)
  assert.deepEqual(messages[1].params,{revision:'r',blocked:true})
  reply(messages[1],{hostTriggers:true})
  await turn()
  assert.equal(messages[2].method,'macro.triggerGate')
  assert.deepEqual(messages[2].params,{revision:'r',blocked:true,macroId:'b'})
  window.rmtReceive({...messages[2],error:{code:'macroConflict'}})
  await turn()
  t.mock.timers.tick(runtimeService.contract.operations.put.timeout+500)
  assert.equal(messages.length,3)
})

test('an older host without automatic execution support is detected once',async()=>{
  let warnings=0
  const calls=[]
  const gate=triggerGate({
    request:async method=>{calls.push(method);return null},
    report:assert.fail,unsupported:()=>warnings++
  })
  gate('before',true)
  await turn()
  gate('after',false)
  assert.deepEqual(calls,['macro.ready'])
  assert.equal(warnings,1)
})

test('a busy host retries readiness using the latest revision without replaying startup',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const messages=[],errors=[]
  window.rmtPost=raw=>{
    const {epoch,id,params:{service,operation,params}}=JSON.parse(raw)
    messages.push({epoch,id,method:service+'.'+operation,params})
  }
  const gate=triggerGate({request,report:e=>errors.push(e.code),unsupported:assert.fail})
  gate('before',false)
  gate('after',false)
  const [initial,update]=messages
  window.rmtReceive({...initial,error:{code:'stateBusy'}})
  reply(update,null)
  await turn()
  t.mock.timers.tick(250)
  assert.equal(messages[2].method,'macro.ready')
  assert.deepEqual(messages[2].params,{revision:'after',blocked:true})
  reply(messages[2],{hostTriggers:true})
  await turn()
  assert.equal(messages[3].method,'macro.triggerGate')
  assert.deepEqual(messages[3].params,{revision:'after',blocked:false})
  reply(messages[3],null)
  assert.deepEqual(errors,['stateBusy'])
})

test('failed or delayed unblocks cannot reopen a newer dialog, even during automatic retries',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const messages=[]
  window.rmtPost=raw=>{
    const {epoch,id,params:{service,operation,params}}=JSON.parse(raw)
    messages.push({epoch,id,method:service+'.'+operation,params})
  }
  const gate=triggerGate({request,report(){},unsupported:assert.fail})
  gate('a',true)
  reply(messages[0],{hostTriggers:true})
  await turn()
  gate('a',false)
  gate('b',true)
  window.rmtReceive({...messages[1],error:{code:'stateBusy'}})
  window.rmtReceive({...messages[2],error:{code:'stateBusy'}})
  await turn()
  t.mock.timers.tick(250)
  assert.deepEqual(messages[3].params,{revision:'b',blocked:true})
  reply(messages[3],null)
  await turn()
  gate('b',false)
  window.rmtReceive({...messages[4],error:{code:'stateBusy'}})
  await turn()
  gate('c',true)
  reply(messages[5],null)
  await turn()
  t.mock.timers.tick(runtimeService.contract.operations.put.timeout+500)
  assert.equal(messages.length,6)
  assert.deepEqual(messages.at(-1).params,{revision:'c',blocked:true})
})

test('page disconnect cancels outstanding calls exactly once with their original epoch',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const sent=[]
  window.rmtPost=raw=>sent.push(JSON.parse(raw))
  const write=request('macro.put',{}), read=request('macro.open',{})
  window.rmtDisconnect()
  window.rmtDisconnect()
  await assert.rejects(write,{code:'writeUnknown'})
  await assert.rejects(read,{code:'disconnected'})
  t.mock.timers.tick(300000)
  assert.equal(sent.length,4)
  assert.deepEqual(sent.slice(2),sent.slice(0,2).map(({epoch,id})=>({epoch,id:0,method:'services.cancel',params:{id}})))
})

test('a delayed host reply after the service budget elapses never settles a write twice',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const sent=[]
  window.rmtPost=raw=>sent.push(JSON.parse(raw))
  const write=send('services.call',{service:'macro',operation:'put',params:{},timeout:200})
  t.mock.timers.tick(699)
  assert.equal(sent.length,1)
  t.mock.timers.tick(1)
  reply(sent[0],{revision:'late'})
  await assert.rejects(write,{code:'writeUnknown'})
  assert.equal(sent[1].method,'services.cancel')
  assert.equal(sent[1].params.id,sent[0].id)
})

for(const change of [{current:false},{object:'elsewhere'},{baseRevision:'unrelated'},{value:{revision:'after',requiresReload:true}}]){
  test('stale or session-bound receipt cannot apply a staged edit '+JSON.stringify(change),async t=>{
    const {editor,messages,applied}=setup(t)
    let mutated=false
    const staged=editor.stage('macro.importPackage',{items:[]},()=>{mutated=true})
    const [write]=messages
    window.rmtReceive({epoch:write.epoch,id:write.id,error:{code:'disconnected'}})
    await turn()
    reply(messages[1],{...committed('after'),...change})
    await assert.rejects(staged)
    assert.equal(editor.revision,'before')
    assert.equal(editor.conflict,true)
    assert.equal(await editor.persist(),false)
    assert.deepEqual(applied,[])
    assert.equal(mutated,false)
    assert.equal(messages.length,2)
  })
}

test('the minimal editor contract can release a conflict without a history provider',async()=>{
  const allowed=new Set(['open','put'])
  let revision='other',calls=[]
  const editor=editorState({
    request:async(method,params)=>{
      const name=method.slice('macro.'.length)
      assert.ok(allowed.has(name))
      calls.push(name)
      if(name==='open'){
        assert.deepEqual(params,{revisionOnly:true})
        return {revision}
      }
      if(params.revision!==revision)throw Object.assign(Error('conflict'),{code:'macroConflict'})
      assert.equal(params.library.items[0].name,'draft')
      return {revision:'committed'}
    },
    uuid:()=>crypto.randomUUID(),library:()=>({items:[{name:'draft'}]}),onChange(){},onSaved(){},report(){}
  })
  editor.open('before')
  editor.changed()
  assert.equal(await editor.persist(),false)
  assert.equal(await editor.persist(),false)
  assert.deepEqual(calls,['put','open'])
  revision='before'
  assert.equal(await editor.persist(),true)
  assert.equal(editor.revision,'committed')
  assert.deepEqual(calls,['put','open','open','put'])
})
