import test from 'node:test'
import assert from 'node:assert/strict'
import {conversationWrites} from '../packs/chat/conversation-writes.js'

const lost=()=>{throw Object.assign(Error('lost'),{code:'writeUnknown'})}
const example=()=>({id:'chat',title:'Title',messages:[{content:'A'}],revision:'r0'})
function fixture(host,record=chat=>chat){
  const calls=[],errors=[]
  let serial=0
  const writer=conversationWrites({
    uuid:()=>String(++serial),record,blocked:()=>false,
    report:error=>errors.push(error.code),
    async request(method,params){
      calls.push([method,structuredClone(params)])
      return host(method,params)
    }
  })
  return {writer,calls,errors,chat:example()}
}
test('a lost rename reply is confirmed by operation and never replayed on exit',async()=>{
  const {writer,chat,calls}=fixture((method,{operationId})=>{
    if(method==='ai.rename')lost()
    assert.equal(operationId,'1')
    return {state:'committed',value:{revision:'r1'}}
  })
  assert.ok(await writer.save(chat))
  assert.ok(await writer.flush({}))
  assert.deepEqual(calls.map(c=>c[0]),['ai.rename','ai.writeStatus'])
  assert.equal(chat.revision,'r1')
})
test('receipt eviction compares the exact submitted document even after newer edits',async()=>{
  const status=Promise.withResolvers()
  const {writer,chat,calls}=fixture((method,params)=>{
    if(method==='ai.writeStatus')return status.promise
    if(method==='ai.read')return {revision:'r1',messages:[{content:'A'}],id:'chat',title:'Title'}
    if(params.revision==='r0')lost()
    assert.equal(params.title,'TitleB')
    assert.ok(!('messages' in params))
    assert.equal(params.revision,'r1')
    return {revision:'r2'}
  })
  const first=writer.save(chat)
  chat.title+='B'
  const next=writer.save(chat)
  status.resolve({state:'unknown'})
  assert.ok(await first)
  assert.ok(await next)
  assert.equal(chat.revision,'r2')
  assert.equal(calls.filter(([m])=>m==='ai.rename').length,2)
})
test('while status is unreachable a flush only rechecks the pending write',async()=>{
  let connected=false
  const {writer,chat,calls}=fixture(method=>{
    if(method==='ai.rename'||!connected)lost()
    return {state:'committed',value:{revision:'r1'}}
  })
  assert.equal(await writer.save(chat),false)
  assert.equal(await writer.flush({}),false)
  connected=true
  assert.ok(await writer.ready(chat))
  assert.equal(calls.filter(([m])=>m==='ai.rename').length,1)
  assert.equal(chat.revision,'r1')
})
test('external edits prevent rebasing until an unchanged local copy has been preserved',async()=>{
  const {writer,chat,calls}=fixture(method=>{
    if(method==='ai.rename')lost()
    if(method==='ai.writeStatus')return {state:'unknown'}
    return {...example(),revision:'foreign',title:'disk'}
  })
  assert.equal(await writer.save(chat),false)
  assert.ok(writer.conflicted(chat))
  assert.equal(await writer.flush({}),false)
  assert.equal(await writer.recover(chat,async()=>{throw Error('full')}),false)
  assert.equal(chat.revision,'r0')
  assert.equal(await writer.recover(chat,async()=>{chat.title='other edit'}),false)
  assert.equal(chat.revision,'r0')
  let copy
  assert.ok(await writer.recover(chat,async value=>{copy=value}))
  assert.equal(copy.local.title,'other edit')
  assert.equal(copy.submitted.title,'Title')
  assert.equal(chat.title,'disk')
  assert.equal(chat.revision,'foreign')
  assert.equal(calls.filter(([m])=>m==='ai.rename').length,1)
})
test('整理结果仅从服务读取，保留旧答复和步骤，不再发布第二次',async()=>{
  const {writer,chat,calls}=fixture(method=>{
    assert.equal(method,'ai.read')
    return {...example(),revision:'r1',messages:[{content:'new',steps:[1],interrupted:{content:'A'}}]}
  })
  chat.messages[0].steps=[1]
  assert.ok(await writer.refresh(chat))
  assert.deepEqual(chat.messages,[{content:'new',steps:[1],interrupted:{content:'A'}}])
  assert.equal(chat.revision,'r1')
  assert.ok(await writer.flush({}))
  assert.deepEqual(calls,[['ai.read',{id:'chat'}]])
})

test('an undelivered save needs no receipt and a new attempt gets its own ID',async()=>{
  const {writer,chat,calls,errors}=fixture((method,{operationId})=>{
    assert.equal(method,'ai.rename')
    if(operationId==='1')throw Object.assign(Error('busy'),{code:'notDispatched'})
    return {revision:'r1'}
  })
  assert.equal(await writer.save(chat),false)
  assert.equal(writer.saved(),false)
  assert.equal(chat.revision,'r0')
  assert.deepEqual(errors,['notDispatched'])
  assert.ok(await writer.save(chat))
  assert.deepEqual(calls.map(([,params])=>params.operationId),['1','2'])
  assert.equal(chat.revision,'r1')
})

test('unchanged disk or a failed receipt resolves uncertainty without replaying the change',async()=>{
  for(const state of ['failed','unknown']){
    const {writer,chat,calls,errors}=fixture(method=>{
      if(method==='ai.rename')lost()
      if(method==='ai.writeStatus')return {state,error:'stale',code:'chatConflict'}
      return example()
    })
    assert.equal(await writer.save(chat),false)
    assert.deepEqual(errors,[state==='failed'?'chatConflict':'notCommitted'])
    assert.equal(writer.conflicted(chat),state==='failed')
    assert.equal(chat.revision,'r0')
    assert.equal(writer.saved(),false)
    assert.deepEqual(calls.map(c=>c[0]),['ai.rename','ai.writeStatus',...state==='failed'?[]:['ai.read']])
  }
})

for(const status of [
  {state:'committed',current:false,value:{revision:'old'}},
  {state:'committed',current:true,object:'another-chat',value:{revision:'other'}},
  {state:'unknown',reason:'expired'},
  {state:'unknown',reason:'unverified'}
]){
  test('preserve both drafts without replay on insufficient evidence '+JSON.stringify(status),async()=>{
    const {writer,chat,calls}=fixture(method=>{
      if(method==='ai.rename')lost()
      if(method==='ai.writeStatus')return status
      throw Error('unexpected fallback')
    })
    assert.equal(await writer.save(chat),false)
    chat.title='later'
    assert.equal(await writer.flush({}),false)
    assert.ok(writer.conflicted(chat))
    assert.equal(chat.revision,'r0')
    assert.equal(writer.recovery()[0].submitted.title,'Title')
    assert.equal(writer.recovery()[0].chat.title,'later')
    assert.deepEqual(calls.map(c=>c[0]),['ai.rename','ai.writeStatus'])
  })
}
