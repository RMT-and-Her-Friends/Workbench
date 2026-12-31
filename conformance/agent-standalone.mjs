// 只启动智能体可执行文件。宿主对端和模型对端只依赖公开帧，不加载对话插件。
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {createInterface} from 'node:readline'
import {mkdtemp,rm,readdir} from 'node:fs/promises'
import {randomUUID} from 'node:crypto'
import {tmpdir} from 'node:os'
import path from 'node:path'
import assert from 'node:assert/strict'
const root=await mkdtemp(path.join(tmpdir(),'agent-only-'))
const exe=path.join(process.env.CARGO_TARGET_DIR,'debug','rmt-agent-service'+(process.platform==='win32'?'.exe':''))
const scope='d'.repeat(64),operationId=randomUUID()
const target={connection:randomUUID(),recipient:'b'.repeat(64),revision:'c'.repeat(64),base:'http://127.0.0.1:9999/v1',model:'sample',images:false,tools:false}
const requests=[]
async function session(test){
  const child=spawn(exe,['--serve'],{stdio:['pipe','pipe','inherit'],windowsHide:true})
  const exit=once(child,'close')
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const next=async()=>{const row=await lines.next();assert.ok(!row.done);return JSON.parse(row.value)}
  const send=data=>child.stdin.write(JSON.stringify(data)+'\n')
  const timer=setTimeout(()=>child.kill(),15000)
  try{
    await once(child,'spawn')
    send({api:1,version:1,registration:1,service:'agent',taskSource:'agent',taskAdmission:1,taskIdentity:1,permissions:['data.private'],
      storage:{version:1,id:'a'.repeat(64),directory:root}})
    assert.equal((await next()).op,'ready')
    let id=0,admitted=false
    await test(async(method,params)=>{
      send({id:++id,epoch:'page',callerScope:scope,serviceClient:true,method:'agent.'+method,params})
      for(;;){
        const frame=await next()
        if(frame.op==='task'){
          if(frame.start){admitted=true;send({taskAdmission:{request:frame.id,state:'active',taskId:'sample-'+id}})}
          continue
        }
        if(frame.op==='service'){
          assert.equal(frame.service,'model')
          assert.equal(frame.request,id)
          let value
          if(!frame.operation)value={service:'model',version:1,plugin:'independent',stamp:'s',activation:'a',instance:'i',operations:['targets','generate']}
          else if(frame.operation==='targets')value={targets:[{target,label:'独立连接',primary:true}]}
          else{
            assert.equal(frame.operation,'generate')
            assert.ok(admitted)
            assert.deepEqual(frame.params.target,target)
            assert.equal(frame.params.tools,undefined)
            requests.push(frame.params)
            value={text:requests.length===1?'中间结论':'最终结论',calls:[]}
          }
          send({rpc:frame.rpc,result:{value}})
          continue
        }
        assert.equal(frame.id,id)
        return frame
      }
    })
    send({shutdown:true})
    child.stdin.end()
    assert.deepEqual(await exit,[0,null])
  }finally{clearTimeout(timer);if(child.exitCode===null)child.kill()}
}
try{
  let plan
  await session(async call=>{
    const choices=await call('targets',{})
    assert.ok(choices.value,JSON.stringify(choices))
    const [choice]=choices.value.targets
    plan={operationId,choice,steps:['提取要点','根据要点归纳'],budget:{rounds:2,inputBytes:1024,outputBytes:1024}}
    const run=await call('run',plan)
    assert.equal(run.value?.state,'completed',JSON.stringify(run))
    assert.equal(run.value.rounds,2)
    assert.equal(requests[1].messages[1].text,'中间结论')
    assert.notEqual(requests[0].operationId,requests[1].operationId)
  })
  await session(async call=>{
    const result=await call('result',{operationId})
    assert.equal(result.value.text,'最终结论')
    assert.ok((await call('run',plan)).error)
    assert.equal(requests.length,2)
  })
  assert.ok(!(await readdir(root)).includes('chats'))
  console.log('通过：独立智能体两轮推理，按任务回执读取结果，重启不重发，无对话库')
}finally{await rm(root,{recursive:true,force:true})}
