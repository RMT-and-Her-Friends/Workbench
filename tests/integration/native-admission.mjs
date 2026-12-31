// Exercise the ordinary native SDK reader with a controllable host peer.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import path from 'node:path'
import {createInterface} from 'node:readline'

const exe=path.join(process.env.CARGO_TARGET_DIR,'debug','examples',process.platform==='win32'?'admitted_task.exe':'admitted_task')
async function connect(features,run){
  const child=spawn(exe,['--serve'],{windowsHide:true,stdio:['pipe','pipe','inherit']})
  const exit=once(child,'close')
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const send=msg=>child.stdin.write(JSON.stringify(msg)+'\n')
  const next=async()=>{
    const frame=await lines.next()
    assert.equal(frame.done,false)
    return JSON.parse(frame.value)
  }
  const timer=setTimeout(()=>child.kill(),16000)
  try{
    send({api:1,service:'echo',version:1,taskSource:'sample',...features})
    assert.equal((await next()).op,'ready')
    await run({send,next,begin:id=>send({method:'echo.admitted',id})})
    send({shutdown:true})
    child.stdin.end()
    assert.deepEqual(await exit,[0,null])
  }finally{
    clearTimeout(timer)
    if(child.exitCode===null)child.kill()
  }
}

await connect({},async({begin,next})=>{
  begin(1)
  assert.match((await next()).error.detail,/tasks\.admission\.v1/)
})
await connect({taskIdentity:1,taskAdmission:1},async({send,begin,next})=>{
  const receipt=(request,state='active')=>send({taskAdmission:{request,state,taskId:'host-'+request}})
  async function start(n,call=n){
    begin(call)
    const frame=await next()
    assert.equal(frame.id,n)
    assert.equal(frame.runId,'1')
    assert.equal(frame.start,true)
    assert.equal(frame.state,'queued')
    assert.equal(frame.canStop,true)
  }
  await start(1)
  assert.deepEqual(await next(),{op:'task',id:1,runId:'1',query:true})
  receipt(1)
  assert.equal((await next()).state,'running')
  assert.deepEqual(await next(),{id:1,value:{taskId:'host-1',runId:'1'}})
  send({control:'stop',run:1})
  assert.equal((await next()).state,'stopped')
  await start(2)
  send({control:'stop',run:2})
  assert.equal((await next()).state,'stopped')
  assert.equal((await next()).id,2)
  receipt(2)
  send({control:'stop',run:1})
  await start(3)
  send({cancel:3})
  assert.equal((await next()).state,'stopped')
  receipt(3)
  await start(4)
  receipt(4,'rejected')
  assert.ok((await next()).error)
  await start(5)
  assert.deepEqual(await next(),{op:'task',id:5,runId:'1',query:true})
  assert.equal((await next()).state,'stopped')
  assert.ok((await next()).error)
  send({id:6,method:'runtime.idle'})
  assert.deepEqual(await next(),{id:6,value:true})
  await start(6,7)
})
console.log('PASS native service task admission, query, cancellation, delayed frames and disconnect')

for(const enabled of [false,true]){
  await connect({taskIdentity:1,taskAdmission:1,taskContinuation:1,...(enabled?{taskIndicator:1}:{})},async({send,next})=>{
    send({method:'echo.admitted',taskOrigin:true,id:13,params:{indicator:true}})
    if(!enabled){
      assert.match((await next()).error.detail,/tasks\.indicator\.v1/)
      return
    }
    const registration=await next()
    assert.equal(registration.indicator,true)
    assert.equal(registration.fromCall,13)
    send({taskAdmission:{request:registration.id,state:'active',taskId:'proof'}})
    assert.equal((await next()).state,'running')
    assert.equal((await next()).value.taskId,'proof')
    send({control:'stop',run:registration.id})
    assert.equal((await next()).state,'stopped')
  })
}
console.log('PASS native service requires continuous indication on the original call and refuses an old peer')

await connect({taskIdentity:1,taskAdmission:1,taskContinuation:1},async({send,next})=>{
  send({method:'echo.admitted',taskOrigin:true,id:20})
  const first=await next()
  assert.equal(first.fromCall,20)
  send({taskAdmission:{request:first.id,state:'active',taskId:'original'}})
  assert.equal((await next()).state,'running')
  assert.equal((await next()).value.taskId,'original')
  send({method:'runtime.drain',id:21})
  assert.deepEqual(await next(),{id:21,value:true})
  const follow=(id,admission,taskId)=>send({id,method:'echo.inspectTask',
    params:{taskId},continuation:{admission,taskId}})
  follow(22,first.id,'other')
  assert.ok((await next()).error)
  follow(23,first.id+1,'original')
  assert.ok((await next()).error)
  follow(24,first.id,'original')
  assert.deepEqual(await next(),{id:24,value:'1'})
  send({method:'echo.say',params:{text:'blocked'},id:25})
  assert.ok((await next()).error)
  send({method:'runtime.drained',id:26,params:{reservation:21}})
  assert.deepEqual(await next(),{id:26,value:false})
  send({control:'stop',run:first.id})
  assert.equal((await next()).state,'stopped')
  follow(27,first.id,'original')
  assert.ok((await next()).error)
  send({method:'runtime.drained',id:28,params:{reservation:21}})
  assert.deepEqual(await next(),{id:28,value:true})
  send({cancel:21})
  send({method:'echo.say',params:{text:'active'},id:29})
  assert.deepEqual(await next(),{id:29,value:'active'})
})
console.log('PASS native task continuation requires both identities and cannot reopen stopped work')

await connect({taskIdentity:1,taskAdmission:1,taskContinuation:1,taskHandover:1},async({send,next})=>{
  send({method:'echo.admitted',taskOrigin:true,id:30})
  const first=await next()
  const taskId='transfer-work'
  send({taskAdmission:{request:first.id,state:'active',taskId}})
  assert.equal((await next()).state,'running')
  assert.equal((await next()).value.taskId,taskId)
  const continuation={admission:first.id,taskId,interaction:'original'}
  const handover={id:'replacement',from:{name:'left',stamp:'l',activationId:'1'},to:{name:'right',stamp:'r',activationId:'2'}}
  const take={method:'echo.take',params:{taskId},continuation}
  send({id:31,...take,params:{taskId,handover}})
  assert.ok((await next()).error)
  send({id:32,...take,handover:{...handover,id:'original'}})
  assert.ok((await next()).error)
  send({id:33,...take,handover,continuation:{...continuation,admission:2}})
  assert.ok((await next()).error)
  send({id:34,...take,handover})
  const accepted=await next()
  assert.equal(accepted.id,34)
  assert.equal(accepted.acceptedHandover,'replacement')
  assert.equal(typeof accepted.value,'string')
  assert.notEqual(accepted.value,handover.id)
  const check=(id,interaction,seal=accepted.value)=>send({id,method:'echo.redeem',params:{taskId,seal},continuation:{...continuation,interaction}})
  check(35,'original')
  assert.deepEqual(await next(),{id:35,value:false})
  check(36,'replacement','stale')
  assert.deepEqual(await next(),{id:36,value:false})
  check(37,'replacement')
  assert.deepEqual(await next(),{id:37,value:true})
  send({control:'stop',run:first.id})
  assert.equal((await next()).state,'stopped')
  send({id:38,...take,handover})
  assert.ok((await next()).error)
})
console.log('PASS explicit native offer with a new credential usable only under the confirmed interaction')
