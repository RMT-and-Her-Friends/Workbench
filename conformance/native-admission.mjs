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
