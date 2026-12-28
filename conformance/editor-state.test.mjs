import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate as turn} from 'node:timers/promises'
import {editorState,triggerGate} from '../ui/macro/editor-state.js'

// Exercise the real serialization, timeout, disconnect and late-reply paths.
globalThis.window=new EventTarget()
const {request}=await import('../ui/protocol.js')
const reply=({epoch,id},value)=>window.rmtReceive({epoch,id,value})
const reject=({epoch,id},detail)=>window.rmtReceive({epoch,id,error:{code:'failed',detail}})
const committed=revision=>({state:'committed',value:{revision}})

function setup(t){
  t.mock.timers.enable({apis:['setTimeout']})
  const messages=[],errors=[],applied=[]
  window.rmtPost=raw=>messages.push(JSON.parse(raw))
  const item={id:'m1',steps:[],triggers:[]}
  const library={items:[item]}
  const editor=editorState({
    request,library:()=>library,uuid:()=>crypto.randomUUID(),onChange(){},
    onSaved:result=>applied.push(result.revision),report:error=>errors.push(error)
  })
  editor.open('before')
  return {editor,item,library,messages,errors,applied}
}

test('a timed-out trigger edit is saved only after confirmation of that operation',async t=>{
  const {editor,item,messages,applied}=setup(t)
  const triggers=[{id:'t1',enabled:true,kind:'startup'}]
  let confirmations=0
  const pending=editor.saveTriggers(item,triggers,10,()=>confirmations++)
  const [write]=messages
  assert.deepEqual(write.params.library,{items:[{...item,triggers,maxRunSeconds:10}]})
  assert.match(write.params.operationId,/^[a-f0-9-]{36}$/)
  t.mock.timers.tick(20000)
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
  t.mock.timers.tick(20000)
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
  window.rmtPost=raw=>messages.push(JSON.parse(raw))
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
  window.rmtPost=raw=>messages.push(JSON.parse(raw))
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
  t.mock.timers.tick(20000)
  assert.equal(messages.length,6)
  assert.deepEqual(messages.at(-1).params,{revision:'c',blocked:true})
})
