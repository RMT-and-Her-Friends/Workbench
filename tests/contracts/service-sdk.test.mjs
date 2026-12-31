// Exercise the public module across a real child process. The test drives
// the same newline-delimited transport that the workbench uses.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtemp,readFile,writeFile,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {createInterface} from 'node:readline'
import test from 'node:test'

const sdk=new URL('../../sdk/service.mjs',import.meta.url).href
async function serviceHome(t,prefix){
  const dir=await mkdtemp(join(tmpdir(),prefix)),children=[]
  // On Windows a child's working directory stays locked until exit. Use
  // one cleanup so a failed assertion cannot skip the child shutdown.
  t.after(async()=>{
    await Promise.all(children.map(stop=>stop()))
    await rm(dir,{recursive:true,force:true,maxRetries:5})
  })
  return {dir,children}
}
function transport(t,code,home){
  const cwd=home?.dir
  const child=spawn(process.execPath,['--input-type=module','--eval',code],{windowsHide:true,cwd})
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const exit=once(child,'close')
  let stderr=''
  child.stderr.setEncoding('utf8').on('data',s=>stderr+=s)
  async function stop(){
    if(child.exitCode===null&&child.signalCode===null)child.kill()
    await exit
  }
  if(home)home.children.push(stop)
  else t.after(stop)
  const send=message=>child.stdin.write(JSON.stringify(message)+'\n')
  const request=(id,operation,params={},owner=null)=>send({id,method:'sample.'+operation,params,owner})
  async function next(){
    const line=await lines.next()
    assert.equal(line.done,false,stderr)
    return JSON.parse(line.value)
  }
  async function close(){
    send({shutdown:true})
    const [code]=await exit
    assert.equal(code,0,stderr)
    assert.equal(stderr,'')
  }
  return {send,next,request,close}
}

async function start(t,activate,hello={}){
  const code='import {serve} from '+JSON.stringify(sdk)+';await serve("sample",1,'+activate.toString()+')'
  const {send,next,request,close}=transport(t,code)
  send({api:1,service:'sample',version:1,...hello})
  assert.deepEqual(await next(),{op:'ready',api:1,service:'sample'})
  return {send,next,request,close}
}

test('ordinary services keep event, cancellation and cleanup semantics without privileged context',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.register('hello',({text},{emit})=>{emit('received',{text});return [ctx.storage,ctx.windowSession]})
    ctx.register('wait',(_, {signal})=>new Promise(resolve=>{
      signal.addEventListener('abort',()=>{ctx.emit('cancelled',{});resolve('late')},{once:true})
    }))
    ctx.register('log',()=>ctx.log('info','ignored'))
    ctx.register('task',()=>ctx.tasks.start({name:'ignored'}))
    return ()=>{if(!ctx.signal.aborted)throw Error('not closed')}
  })
  request(1,'hello',{text:'你好'})
  assert.deepEqual(await next(),{event:'sample.received',data:{text:'你好'}})
  assert.deepEqual(await next(),{id:1,value:[null,null]})
  request(2,'wait')
  send({cancel:2})
  assert.equal((await next()).event,'sample.cancelled')
  request(3,'log')
  assert.match((await next()).error.detail,/journal.write/)
  request(4,'task')
  assert.match((await next()).error.detail,/taskSource/)
  send({id:5,method:'runtime.idle'})
  assert.deepEqual(await next(),{id:5,value:true})
  await close()
})

test('service jobs pause, resume and stop by run ID, with natural completion winning races',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    const jobs=new Map()
    let confirm
    ctx.register('start',()=>{
      const task=ctx.tasks.start({name:'同名',pause(){},resume(){},stop:()=>new Promise(resolve=>{confirm=resolve})})
      jobs.set(task.id,task)
      task.update({stage:'测试',step:1})
      return task.id
    })
    ctx.register('complete',({id})=>jobs.get(id).finish('success','完成'))
    ctx.register('confirm',()=>confirm())
  },{taskSource:'analysis'})
  async function startJob(requestId){
    request(requestId,'start')
    const record=await next()
    assert.equal(record.op,'task')
    assert.equal(record.start,true)
    assert.equal(record.source,'analysis')
    assert.equal(record.canStop,true)
    assert.equal(record.canPause,true)
    assert.equal((await next()).step,1)
    assert.deepEqual(await next(),{id:requestId,value:record.id})
    return record.id
  }
  const a=await startJob(1),b=await startJob(2)
  assert.notEqual(a,b)
  send({control:'pause',run:a})
  assert.equal((await next()).canPause,false)
  const paused=await next()
  assert.equal(paused.id,a)
  assert.equal(paused.state,'paused')
  assert.equal(paused.canResume,true)
  send({control:'resume',run:a})
  assert.equal((await next()).canResume,false)
  assert.equal((await next()).state,'running')
  send({control:'stop',run:a})
  assert.equal((await next()).state,'stopping')
  request(3,'complete',{id:a})
  assert.equal((await next()).state,'success')
  assert.equal((await next()).id,3)
  request(4,'confirm')
  assert.equal((await next()).id,4)
  send({id:5,method:'runtime.idle'})
  assert.equal((await next()).value,false)
  send({control:'stop',run:b})
  assert.equal((await next()).state,'stopping')
  request(6,'confirm')
  const ack=[await next(),await next()]
  assert.equal(ack.find(r=>r.id===b).state,'stopped')
  send({id:7,method:'runtime.idle'})
  assert.equal((await next()).value,true)
  await close()
})

test('an interrupted invocation still identifies the unconfirmed operation and checks its receipt',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.register('run',async()=>{
      const batch=await ctx.tools.entries('actions')
      try{
        await batch.tools[0].invoke({})
      }catch(error){
        let invalid=false
        if(error.operation){
          try{await ctx.tools.status('actions',error.operation.id)}
          catch{invalid=true}
        }
        return {operation:error.operation,evidence:error.evidence,invalid}
      }finally{batch.release()}
    })
  })
  request(1,'run')
  send({rpc:(await next()).rpc,result:[{spec:{readOnly:false}}]})
  const invocation=await next()
  send({rpc:invocation.rpc,error:'channel closed'})
  const read=await next()
  assert.equal(read.op,'toolStatus')
  const id=invocation.operation.id
  assert.equal(read.operationId,id)
  // A contradictory "returned but not sent" record is never a valid receipt.
  send({rpc:read.rpc,result:{id,attempts:[{number:1,state:'returned',evidence:{delivery:'notSent'},startedAt:100}]}})
  assert.equal((await next()).op,'release')
  assert.deepEqual(await next(),{id:1,value:{operation:invocation.operation,evidence:{delivery:'unconfirmed'},invalid:true}})
  await close()
})

test('tool operation evidence travels outside arguments and the SDK queries without replay',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.register('run',async()=>{
      const operation=ctx.tools.operation()
      const batch=await ctx.tools.entries('actions')
      try{
        await batch.tools[0].invoke({value:'example'},{operation})
        throw Error('expected failed write')
      }catch(error){
        const receipt=await ctx.tools.status('actions',operation.id)
        return {id:operation.id,evidence:error.evidence,legacy:error.cause.Reported.effect,receipt}
      }finally{batch.release()}
    })
  })
  request(1,'run')
  const batch=await next()
  assert.equal(batch.op,'entries')
  send({rpc:batch.rpc,result:[{spec:{readOnly:false}}]})
  const invocation=await next()
  assert.equal(invocation.op,'invoke')
  assert.equal(invocation.evidenceVersion,1)
  const id=invocation.operation.id
  assert.match(id,/^[A-Za-z0-9_-]{32}$/)
  assert.deepEqual(invocation.operation,{id,number:1})
  assert.deepEqual(invocation.args,{value:'example'})
  send({rpc:invocation.rpc,result:{Err:{Reported:{message:'failure',effect:'none',timeout:false}}}})
  const read=await next()
  assert.deepEqual(read,{op:'toolStatus',rpc:read.rpc,mode:'actions',operationId:id})
  const evidence={delivery:'responded',reported:'none'}
  const receipt={id,attempts:[{number:1,state:'failed',evidence,startedAt:101}]}
  send({rpc:read.rpc,result:receipt})
  assert.equal((await next()).op,'release')
  assert.deepEqual(await next(),{id:1,value:{id,evidence,legacy:'unknown',receipt}})
  await close()
})

test('broker multiplexes service calls, checks, tool errors, cancellation and lease release',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.register('catalog',()=>ctx.tools.snapshot())
    ctx.register('read',(_,context)=>({legacy:typeof ctx.tools.skill,chosen:context.skills??[],scope:context.callerScope}))
    ctx.register('run',async({fail},{signal})=>{
      const batch=await ctx.tools.entries('actions')
      try{
        return await batch.tools[0].invoke({x:1},{signal,beforeClick:()=>fail?null:'verified'})
      }finally{batch.release()}
    })
  },{permissions:['tools.catalog']})
  request(1,'run')
  const batch=await next()
  assert.equal(batch.op,'entries')
  assert.equal(batch.mode,'actions')
  request(2,'catalog')
  const snapshot=await next()
  assert.equal(snapshot.op,'snapshot')
  send({rpc:snapshot.rpc,result:{tools:[]}})
  assert.deepEqual(await next(),{id:2,value:{tools:[]}})
  const guide={mode:'manual',instructions:'skill body',resources:[]}
  request(6,'read',{command:'/sample:manual',skills:[guide],callerScope:'a'.repeat(64)})
  assert.deepEqual(await next(),{id:6,value:{legacy:'undefined',chosen:[]}})
  send({id:7,method:'sample.read',params:{callerScope:'a'.repeat(64)},skills:[guide],callerScope:'b'.repeat(64)})
  assert.deepEqual(await next(),{id:7,value:{legacy:'undefined',chosen:[guide],scope:'b'.repeat(64)}})
  async function invoke(lease){
    send({rpc:lease.rpc,result:[{spec:{id:'demo'}}]})
    const invocation=await next()
    assert.equal(invocation.op,'invoke')
    assert.equal(invocation.batch,lease.batch)
    assert.equal(invocation.index,0)
    assert.equal(invocation.check,true)
    return invocation.rpc
  }
  const rpc=await invoke(batch)
  send({rpc,check:true})
  assert.deepEqual(await next(),{op:'checked',rpc,result:{Ok:'verified'}})
  send({rpc,result:{Ok:123}})
  assert.deepEqual(await next(),{op:'release',batch:batch.batch})
  assert.deepEqual(await next(),{id:1,value:123})
  request(3,'run',{fail:true})
  const denied=await invoke(await next())
  send({rpc:denied,check:true})
  assert.deepEqual((await next()).result,{Err:'Changed'})
  send({rpc:denied,result:{Err:'Changed'}})
  assert.equal((await next()).op,'release')
  assert.equal((await next()).error.code,'service')
  request(4,'run')
  const pending=await invoke(await next())
  send({cancel:4})
  assert.deepEqual(await next(),{op:'cancel',rpc:pending})
  send({rpc:pending,result:{Err:'Cancelled'}})
  assert.equal((await next()).op,'release')
  request(5,'catalog')
  send({rpc:(await next()).rpc,error:'未授权'})
  assert.deepEqual(await next(),{id:5,error:{code:'service',detail:'未授权'}})
  await close()
})

test('background lifecycle, shortcuts and logging share one connection without an ambient run owner',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.on('background',async()=>{
      await ctx.shortcuts.register('Ctrl+Shift+K')
      ctx.log('info','已启动')
      return true
    })
    ctx.on('hide',()=>ctx.shortcuts.unregister('Ctrl+Shift+K'))
    ctx.on('emergency',()=>ctx.emit('stopped',true))
    ctx.register('verify',(_, request)=>[ctx.storage.directory,ctx.windowSession,Object.hasOwn(request,'owner'),ctx.providerStamp])
  },{permissions:['journal.write','data.private','window.session'],storage:{version:1,id:'b'.repeat(64),directory:tmpdir()},window:'session',providerStamp:'e'.repeat(64)})
  send({id:1,method:'runtime.background'})
  const key=await next()
  assert.equal(key.op,'shortcuts')
  assert.equal(key.action,'register')
  send({rpc:key.rpc,result:null})
  assert.equal((await next()).op,'log')
  assert.deepEqual(await next(),{id:1,value:true})
  request(3,'verify',{},'source')
  assert.deepEqual((await next()).value,[tmpdir(),'session',false,'e'.repeat(64)])
  send({emergency:true})
  assert.deepEqual(await next(),{event:'sample.stopped',data:true})
  send({emergency:true,emergencyReceipt:'2'})
  assert.deepEqual(await next(),{event:'sample.stopped',data:true})
  assert.deepEqual(await next(),{emergencyReceipt:'2',accepted:true})
  send({id:4,method:'runtime.hide'})
  const release=await next()
  assert.equal(release.action,'unregister')
  send({rpc:release.rpc,result:null})
  assert.deepEqual(await next(),{id:4,value:null})
  await close()
})

test('only the declared source is reported and shutdown aborts a pending host call',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let cancelled=false
    ctx.onDispose(()=>{if(!cancelled)throw Error('request was not cancelled')})
    ctx.register('start',params=>{
      const job=ctx.tasks.start(params)
      job.update({state:'approval',stage:'等待确认'})
      return job.id
    })
    ctx.register('query',async(_, {signal})=>{
      signal.addEventListener('abort',()=>{cancelled=true},{once:true})
      return ctx.tools.snapshot()
    })
  },{permissions:['tools.catalog'],taskSource:'job'})
  request(1,'start',{id:'run-a',source:'other',name:'任务'})
  const task=await next()
  assert.equal(task.source,'job')
  assert.equal(task.id,'run-a')
  assert.equal((await next()).state,'approval')
  assert.deepEqual(await next(),{id:1,value:'run-a'})
  request(2,'start',{id:'run-a',name:'冲突'})
  assert.equal((await next()).error.code,'service')
  request(3,'query')
  assert.equal((await next()).op,'snapshot')
  send({id:4,method:'runtime.idle'})
  assert.equal((await next()).value,false)
  await close()
})

test('a replacement service can restore state without invoking startup',{timeout:8000},async t=>{
  const {send,next,close}=await start(t,ctx=>{
    let count=0
    ctx.on('background',()=>++count)
    ctx.on('resume',()=>({resumed:true,count}))
  })
  send({id:1,method:'runtime.resume'})
  assert.deepEqual(await next(),{id:1,value:{resumed:true,count:0}})
  await close()
})

test('quiescence reserves admission until the matching release and preserves prior user state',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let held=false
    ctx.on('quiesce',({signal})=>{
      held=true
      signal.addEventListener('abort',()=>{held=false;ctx.emit('released',null)},{once:true})
      return true
    })
    ctx.register('run',()=>held?'held':'ok')
  })
  send({id:11,method:'runtime.quiesce'})
  assert.deepEqual(await next(),{id:11,value:true})
  send({cancel:10})
  request(12,'run')
  assert.match((await next()).error.detail,/停用/)
  send({cancel:11})
  assert.equal((await next()).event,'sample.released')
  request(13,'run')
  assert.deepEqual(await next(),{id:13,value:'ok'})
  await close()
})

test('a refused quiesce releases the tentative reservation and answers the caller',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.on('quiesce',()=>false)
    ctx.register('run',()=>true)
  })
  send({id:9,method:'runtime.quiesce'})
  assert.deepEqual(await next(),{id:9,value:false})
  request(10,'run')
  assert.deepEqual(await next(),{id:10,value:true})
  await close()
})

test('only the service envelope delegates and each invocation keeps its own reference',{timeout:8000},async t=>{
  const {request,send,next,close}=await start(t,ctx=>ctx.register('forward',async(params,{delegate})=>{
    if(!delegate)return false
    await delegate(params)
  }))
  const params={delegation:'forged',request:2,token:'not a grant',text:'different'}
  request(1,'forward',params)
  assert.deepEqual(await next(),{id:1,value:false})
  for(const id of [2,3])send({id,method:'sample.forward',params,delegation:'permit-'+id})
  const calls=[await next(),await next()]
  for(const [index,frame] of calls.entries()){
    const id=index+2
    assert.deepEqual(frame,{op:'delegate',rpc:frame.rpc,request:id,token:'permit-'+id})
  }
  assert.notEqual(calls[0].rpc,calls[1].rpc)
  for(const {rpc,request:id} of calls.reverse()){
    send({rpc,result:null})
    assert.deepEqual(await next(),{id,value:null})
  }
  await close()
})

test('delegation accepts only a null acknowledgement and never forwards a broker payload',{timeout:8000},async t=>{
  const {send,next,close}=await start(t,ctx=>ctx.register('save',(_,{delegate})=>delegate()))
  for(const [i,ack] of [{},{result:{private:'not a deliverable'}}].entries()){
    const id=1+i
    send({id,method:'sample.save',params:{},delegation:'permit'})
    const {rpc}=await next()
    send({rpc,...ack})
    const reply=await next()
    assert.equal(reply.id,id)
    assert.ok(reply.error)
    assert.ok(!JSON.stringify(reply).includes('not a deliverable'))
  }
  await close()
})

test('a delayed service control cannot follow a reused local run ID on the same connection',{timeout:8000},async t=>{
  const {request,send,next,close}=await start(t,ctx=>{
    let current,stopped=0
    ctx.register('begin',()=>{
      current=ctx.tasks.start({id:'1',name:'sample',stop(){stopped++}})
      return current.id
    })
    ctx.register('complete',()=>current.finish())
    ctx.register('count',()=>stopped)
  },{taskSource:'sample',taskIdentity:1})
  request(1,'begin')
  const first=await next()
  assert.equal(first.runId,'1')
  assert.notEqual(first.id,'1')
  assert.equal((await next()).value,'1')
  request(2,'complete')
  assert.equal((await next()).id,first.id)
  assert.equal((await next()).id,2)
  request(3,'begin')
  const second=await next()
  assert.equal(second.runId,'1')
  assert.notEqual(second.id,first.id)
  assert.equal((await next()).value,'1')
  send({run:first.id,control:'stop'})
  send({run:'1',control:'stop'})
  request(4,'count')
  assert.deepEqual(await next(),{id:4,value:0})
  send({run:second.id,control:'stop'})
  assert.equal((await next()).state,'stopping')
  assert.equal((await next()).state,'stopped')
  request(5,'count')
  assert.deepEqual(await next(),{id:5,value:1})
  await close()
})

test('an admitted task waits for a confirmed receipt, queries after loss and ignores late approvals',{timeout:8000},async t=>{
  const {request,send,next,close}=await start(t,ctx=>{
    let actions=0
    ctx.register('begin',async(_,{signal})=>{
      const job=await ctx.tasks.admit({id:'1',name:'export',stop(){}},{signal,timeout:120})
      actions++
      job.finish('success','done')
      return job.taskId
    })
    ctx.register('count',()=>actions)
  },{taskSource:'sample',taskIdentity:1,taskAdmission:1})
  const ack=(request,state,taskId)=>send({taskAdmission:{request,state,taskId}})
  request(1,'begin')
  const initial=await next()
  assert.equal(initial.state,'queued')
  assert.equal(initial.runId,'1')
  assert.equal(initial.id,1)
  const query=await next()
  assert.equal(query.query,true)
  assert.equal(query.id,1)
  assert.equal(query.start,undefined)
  ack(1,'active','task-one')
  assert.equal((await next()).state,'running')
  assert.equal((await next()).state,'success')
  assert.deepEqual(await next(),{id:1,value:'task-one'})
  for(const [n,state] of [[2,'rejected'],[3,'unknown'],[4,'terminal'],[5,'stopping']]){
    request(n,'begin')
    assert.equal((await next()).id,n)
    ack(1,'active','late')
    ack(n,state)
    const reply=await next()
    assert.ok((reply.op==='task'?await next():reply).error)
  }
  request(6,'begin')
  const last=await next()
  send({control:'stop',run:last.id})
  assert.equal((await next()).state,'stopped')
  assert.ok((await next()).error)
  ack(6,'active','late')
  request(7,'count')
  assert.deepEqual(await next(),{id:7,value:1})
  await close()
})

test('required admission never falls back to unacknowledged work on a legacy host',{timeout:8000},async t=>{
  const {request,next,close}=await start(t,ctx=>{
    ctx.register('begin',async()=>ctx.tasks.admit({id:'1',name:'export',stop(){}}))
  },{taskSource:'sample'})
  request(1,'begin')
  assert.match((await next()).error.detail,/tasks\.admission\.v1/)
  await close()
})

test('a missing query reply or cancellation releases the waiting task without running it',{timeout:8000},async t=>{
  const {request,send,next,close}=await start(t,ctx=>{
    let started=0
    ctx.register('begin',async({timeout},{signal})=>{
      const task=await ctx.tasks.admit({id:'1',name:'sample',stop(){}},{signal,timeout})
      started++
      task.finish()
    })
    ctx.register('count',()=>started)
  },{taskSource:'sample',taskIdentity:1,taskAdmission:1})
  request(1,'begin',{timeout:60})
  assert.equal((await next()).state,'queued')
  assert.deepEqual(await next(),{op:'task',source:'sample',id:1,runId:'1',query:true})
  assert.equal((await next()).state,'stopped')
  assert.match((await next()).error.detail,/没有开始/)
  request(2,'begin',{timeout:5000})
  const second=await next()
  assert.equal(second.id,2)
  send({taskAdmission:{request:1,state:'active',taskId:'expired'}})
  send({cancel:2})
  assert.equal((await next()).state,'stopped')
  send({taskAdmission:{request:2,state:'active',taskId:'cancelled'}})
  request(3,'count')
  assert.deepEqual(await next(),{id:3,value:0})
  send({id:4,method:'runtime.idle'})
  assert.deepEqual(await next(),{id:4,value:true})
  request(5,'begin',{timeout:30000})
  assert.equal((await next()).state,'queued')
  await close()
})

test('a pending quiesce blocks new task admissions even from a background hook',{timeout:8000},async t=>{
  const {send,next,close}=await start(t,ctx=>{
    ctx.on('quiesce',async()=>{
      try{await ctx.tasks.admit({id:'1',name:'sample',stop(){}})}
      catch(error){return /停用/.test(error.message)}
      return false
    })
  },{taskSource:'sample',taskIdentity:1,taskAdmission:1})
  send({id:11,method:'runtime.quiesce'})
  assert.deepEqual(await next(),{id:11,value:true})
  send({cancel:11})
  await close()
})

test('shared transport keeps registration, failure, cancellation and shutdown local to each channel',{timeout:8000},async t=>{
  const home=await serviceHome(t,'workbench-service-channels-'),{dir}=home
  const names=['one','two','broken']
  const channels=Object.fromEntries(names.map(id=>[id,{contract:{
    publisher:'example',contractId:id,requires:['read'],operations:{show:{},wait:{}}
  }}]))
  await writeFile(join(dir,'plugin.json'),JSON.stringify({extensions:{'local.rmt.workbench':{runtimeService:{channels}}}}))
  const {send,next,close}=transport(t,`import {serveChannels} from ${JSON.stringify(sdk)}
    const activate=ctx=>{
      ctx.register('show',()=>ctx.id)
      ctx.register('wait',(_, {signal})=>new Promise(resolve=>{
        signal.addEventListener('abort',()=>{if(!ctx.signal.aborted)ctx.emit('cancelled',ctx.id);resolve('late')})
      }))
    }
    await serveChannels({
      one:{version:1,activate},two:{version:2,activate},
      broken:{version:1,activate(){throw Error('private startup data')}}
    })`,home)
  send({api:1,channels:Object.fromEntries(names.map(service=>[service,
    {api:1,registration:1,service,version:service==='two'?2:1}]))})
  const frames=new Map()
  for(const _ of names){
    const {channel,frame}=await next()
    frames.set(channel,frame)
  }
  assert.deepEqual(frames.get('broken'),{api:1,op:'rejected',service:'broken'})
  for(const name of ['one','two']){
    assert.equal(frames.get(name).registration.contractId,name)
    send({channel:name,frame:{id:1,method:name+'.wait'}})
  }
  send({channel:'two',frame:{cancel:1}})
  assert.deepEqual(await next(),{channel:'two',frame:{event:'two.cancelled',data:'two'}})
  send({channel:'one',frame:{shutdown:true}})
  send({channel:'two',frame:{id:2,method:'two.show'}})
  assert.deepEqual(await next(),{channel:'two',frame:{id:2,value:'two'}})
  await close()
})

function serviceExample(source){
  const doc=source.replace(/\r\n?/g,'\n')
  const heading='## 同包提供多项服务\n'
  const begin=doc.indexOf(heading)
  assert.notEqual(begin,-1,'服务插件 SDK 缺少同包提供多项服务章节')
  const section=doc.slice(begin+heading.length).split('\n## ')[0]
  function extract(language){
    const fence='```'
    const body=section.split(fence+language+'\n')[1]
    assert.ok(body?.includes('\n'+fence),'示例缺少完整的 '+language+' 代码块')
    return body.split('\n'+fence)[0]
  }
  return {raw:extract('json'),code:extract('js').replace('./service.mjs',sdk)}
}

test('the documented two-service manifest can grant both channels or just one',{timeout:8000},async t=>{
  const home=await serviceHome(t,'workbench-sdk-example-'),{dir}=home
  const doc=await readFile(new URL('../../docs/服务插件SDK.md',import.meta.url),'utf8')
  const {raw,code}=serviceExample(doc)
  for(const newline of ['\n','\r\n']){
    assert.deepEqual(serviceExample(doc.replace(/\r?\n/g,newline)),{raw,code})
  }
  await writeFile(join(dir,'plugin.json'),raw)
  const plugin=JSON.parse(raw).extensions['local.rmt.workbench']
  assert.deepEqual(plugin.requires.capabilities,['services.bindings.v1','services.channels.v1'])
  const {provides}=plugin.runtimeService
  for(const allowed of [['export','measure'],['measure']]){
    const {send,next,close}=transport(t,code,home)
    send({api:1,channels:Object.fromEntries(allowed.map(service=>[service,
      {api:1,registration:1,service,version:provides[service]}]))})
    const opened=new Set()
    for(const _ of allowed){
      const {channel,frame}=await next()
      opened.add(channel)
      assert.equal(frame.registration.contractId,channel)
      assert.equal(frame.version,provides[channel])
    }
    assert.deepEqual(opened,new Set(allowed))
    for(const channel of allowed){
      send({channel,frame:{id:1,method:channel+'.read',params:{}}})
      assert.deepEqual(await next(),{channel,frame:{id:1,value:channel==='export'?'CSV':1}})
    }
    await close()
  }
})

test('drain stops admission while the original task can finish, and only its own lease reopens work',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    ctx.register('run',()=>ctx.tasks.start({id:'work',name:'meter',stop(){}}).id)
    ctx.on('drain',({signal})=>{
      signal.addEventListener('abort',()=>ctx.emit('released',null),{once:true})
      try{ctx.tasks.start({id:'timer',name:'must not start'})}
      catch(e){return e.message.includes('停用')}
      return false
    })
    ctx.on('background',()=>ctx.emit('overrun',true))
    ctx.on('resume',()=>true)
  },{taskSource:'sample'})
  request(1,'run')
  const live=await next()
  assert.equal(live.state,'running')
  assert.equal((await next()).value,'work')
  send({id:2,method:'runtime.drain'})
  assert.deepEqual(await next(),{id:2,value:true})
  const check=async(id,reservation,value)=>{
    send({id,method:'runtime.drained',params:{reservation}})
    assert.deepEqual(await next(),{id,value})
  }
  await check(3,2,false)
  send({cancel:3})
  for(const [id,method] of [[4,'sample.run'],[5,'runtime.background'],[6,'runtime.resume']]){
    send({id,method})
    const reply=await next()
    assert.equal(reply.id,id)
    assert.match(reply.error.detail,/停用/)
  }
  send({control:'stop',run:live.id})
  assert.equal((await next()).state,'stopping')
  assert.equal((await next()).state,'stopped')
  await check(7,3,false)
  await check(8,2,true)
  send({cancel:2})
  assert.equal((await next()).event,'sample.released')
  request(9,'run')
  assert.equal((await next()).state,'running')
  assert.equal((await next()).value,'work')
  await close()
})

test('cancelled drain callbacks cannot release a newer hold or acknowledge it early',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let attempts=0,finish
    ctx.register('run',()=>1)
    ctx.on('emergency',()=>{finish(false);ctx.emit('late',true)})
    ctx.on('drain',()=>{
      if(++attempts===1)return new Promise(resolve=>{finish=resolve;ctx.emit('pending',true)})
      return attempts===2
    })
  })
  send({id:10,method:'runtime.drain'})
  assert.equal((await next()).event,'sample.pending')
  send({id:11,method:'runtime.drained',params:{reservation:10}})
  assert.deepEqual(await next(),{id:11,value:false})
  send({cancel:10})
  send({id:12,method:'runtime.drain'})
  assert.deepEqual(await next(),{id:12,value:true})
  send({emergency:true})
  assert.equal((await next()).event,'sample.late')
  request(13,'run')
  assert.match((await next()).error.detail,/停用/)
  send({cancel:12})
  send({id:14,method:'runtime.drain'})
  assert.deepEqual(await next(),{id:14,value:false})
  request(15,'run')
  assert.deepEqual(await next(),{id:15,value:1})
  await close()
})

test('the documented scheduler holds autonomous ticks without clearing the user pause',{timeout:12000},async t=>{
  const doc=(await readFile(new URL('../../docs/服务插件SDK.md',import.meta.url),'utf8')).replaceAll('\r\n','\n')
  const section=doc.split('### 等待任务收尾后停用\n')[1].split('\n### ')[0]
  const example=section.split('```js\n')[1].split('\n```')[0]
  const {send,next,request,close}=await start(t,`ctx=>{
    let paused=false,count=0
    const userPaused=()=>paused
    const tick=()=>count++
    ${example}
    ctx.register('pause',p=>paused=p.value)
    ctx.on('hide',async()=>{
      const before=count
      await new Promise(resolve=>setTimeout(resolve,460))
      return count-before
    })
  }`)
  async function sample(id,active){
    send({id,method:'runtime.hide'})
    const result=await next()
    assert.equal(result.id,id)
    assert.ok(active?result.value>0:result.value===0,JSON.stringify(result))
  }
  async function hold(id){
    send({id,method:'runtime.drain'})
    assert.deepEqual(await next(),{id,value:true})
  }
  await sample(1,true)
  await hold(2)
  await sample(3,false)
  send({cancel:2})
  await sample(4,true)
  request(5,'pause',{value:true})
  assert.deepEqual(await next(),{id:5,value:true})
  await hold(6)
  send({cancel:6})
  await sample(7,false)
  await close()
})

test('a task continuation is pinned to the live admission and cannot create a sibling while draining',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let job
    ctx.on('drain',()=>true)
    ctx.register('launch',async (_,{admitTask})=>{
      job=await admitTask({id:'local',name:'export',stop(){}})
      return job.taskId
    })
    ctx.register('respond',({finish},{task})=>{
      if(!task||task.id!==job.id||task.taskId!==job.taskId)throw Error('wrong task')
      const current=task.taskId
      if(finish)job.finish()
      return current
    })
  },{taskAdmission:1,taskIdentity:1,taskSource:'test',taskContinuation:1})
  send({id:17,method:'sample.launch',taskOrigin:true})
  const report=await next()
  assert.equal(report.fromCall,17)
  assert.equal(report.id,1)
  send({taskAdmission:{request:report.id,state:'active',taskId:'live-17'}})
  assert.equal((await next()).state,'running')
  assert.deepEqual(await next(),{id:17,value:'live-17'})
  send({id:18,method:'runtime.drain'})
  assert.equal((await next()).value,true)
  const sendTo=(id,admission,taskId,finish=false)=>send({
    id,method:'sample.respond',params:{finish},continuation:{admission,taskId}
  })
  request(19,'respond',{continuation:{admission:1,taskId:'live-17'}})
  assert.ok((await next()).error)
  sendTo(20,2,'live-17')
  assert.ok((await next()).error)
  sendTo(21,1,'wrong')
  assert.ok((await next()).error)
  sendTo(22,1,'live-17')
  assert.deepEqual(await next(),{id:22,value:'live-17'})
  sendTo(23,1,'live-17',true)
  assert.equal((await next()).state,'success')
  assert.deepEqual(await next(),{id:23,value:'live-17'})
  sendTo(24,1,'live-17')
  assert.ok((await next()).error)
  await close()
})

test('the documented task continuation uses the host number and retires after stop',{timeout:8000},async t=>{
  const doc=(await readFile(new URL('../../docs/服务插件SDK.md',import.meta.url),'utf8')).replaceAll('\r\n','\n')
  const section=doc.split('### 只跟进已经接纳的任务\n')[1].split('\n### ')[0]
  const sample=language=>section.split('```'+language+'\n')[1].split('\n```')[0]
  const {start:open,inspect}=JSON.parse(sample('json'))
  assert.equal(open.task.opens,inspect.task.continues)
  const {send,next,close}=await start(t,'ctx=>{'+sample('js')+'}',{
    taskAdmission:1,taskIdentity:1,taskSource:'example',taskContinuation:1
  })
  send({id:4,method:'sample.start',taskOrigin:true})
  const queued=await next()
  assert.equal(queued.fromCall,4)
  const taskId='host-57',admission=queued.id
  send({taskAdmission:{request:admission,state:'active',taskId}})
  assert.equal((await next()).state,'running')
  assert.deepEqual(await next(),{id:4,value:taskId})
  const lookup=id=>send({id,method:'sample.inspect',params:{[inspect.task.field]:taskId},continuation:{admission,taskId}})
  lookup(5)
  assert.deepEqual(await next(),{id:5,value:queued.runId})
  send({control:'stop',run:admission})
  assert.equal((await next()).state,'stopping')
  assert.equal((await next()).state,'stopped')
  lookup(6)
  assert.ok((await next()).error)
  await close()
})

test('an accepted handover is an explicit proposal for a live task, never a page parameter',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let leaked
    ctx.on('drain',()=>true)
    ctx.register('start',async (_,{admitTask})=>(await admitTask({id:'item',name:'job',stop(){}})).taskId)
    ctx.register('read',(_,{task,handover})=>[task?.interaction,handover?.id])
    ctx.register('take',({mode},{task,handover})=>{
      if(!task||!handover)throw Error('missing offer')
      if(mode==='plain')return 4
      if(mode==='wrong')return leaked
      if(mode==='deny')throw Error('refused')
      if(mode==='replay')return handover.accept('old')
      if(!Object.isFrozen(handover)||!Object.isFrozen(task))throw Error('mutable')
      if(handover.from.name!=='left'||handover.to.name!=='right')throw Error('identity')
      leaked=handover.accept('issued-'+handover.id)
      return leaked
    })
  },{taskAdmission:1,taskIdentity:1,taskSource:'test',taskContinuation:1,taskHandover:1})
  send({id:10,method:'sample.start',taskOrigin:true})
  const report=await next()
  send({taskAdmission:{request:report.id,state:'active',taskId:'one'}})
  assert.equal((await next()).state,'running')
  assert.deepEqual(await next(),{id:10,value:'one'})
  send({id:11,method:'runtime.drain'})
  assert.equal((await next()).value,true)
  const continuation={taskId:'one',admission:report.id,interaction:'original'}
  const from={name:'left',stamp:'l',activationId:'a'},to={name:'right',stamp:'r',activationId:'b'}
  const proposal={id:'new-12',from,to}
  request(12,'take',{handover:proposal,continuation})
  assert.ok((await next()).error)
  const offer=(id,mode,extra={})=>send({id,method:'sample.take',params:{mode},continuation,handover:{...proposal,id:'new-'+id,...extra}})
  offer(13,'plain')
  assert.ok((await next()).error)
  offer(14,'deny')
  assert.ok((await next()).error)
  offer(15,'accept')
  assert.deepEqual(await next(),{id:15,value:'issued-new-15',acceptedHandover:'new-15'})
  offer(16,'wrong')
  assert.ok((await next()).error)
  offer(17,'replay',{id:continuation.interaction})
  assert.ok((await next()).error)
  send({id:18,method:'sample.read',continuation:{...continuation,interaction:'new-15'}})
  assert.deepEqual(await next(),{id:18,value:['new-15',null]})
  send({control:'stop',run:report.id})
  assert.equal((await next()).state,'stopping')
  assert.equal((await next()).state,'stopped')
  offer(19,'accept')
  assert.ok((await next()).error)
  await close()
})

test('a continuous indicator is negotiated before work and has no one-way fallback',{timeout:8000},async t=>{
  for(const enabled of [false,true]){
    const {request,send,next,close}=await start(t,ctx=>{
      let effects=0
      const info={id:'same',name:'sync',indicator:true,stop(){}}
      ctx.register('direct',()=>ctx.tasks.start(info).id)
      ctx.register('launch',async()=>{
        const job=await ctx.tasks.admit(info)
        effects++
        return job.taskId
      })
      ctx.register('effects',()=>effects)
    },{taskSource:'test',taskIdentity:1,taskAdmission:1,...(enabled?{taskIndicator:1}:{})})
    request(1,'direct')
    assert.match((await next()).error.detail,/tasks\.indicator\.v1/)
    request(2,'launch')
    if(enabled){
      const pending=await next()
      assert.equal(pending.indicator,true)
      assert.equal(pending.state,'queued')
      request(3,'effects')
      assert.equal((await next()).value,0)
      send({taskAdmission:{request:pending.id,state:'rejected'}})
      assert.ok((await next()).error)
      request(4,'launch')
      const second=await next()
      send({taskAdmission:{request:second.id,state:'active',taskId:'visible'}})
      assert.equal((await next()).state,'running')
      assert.equal((await next()).value,'visible')
      send({control:'stop',run:second.id})
      assert.equal((await next()).state,'stopping')
      assert.equal((await next()).state,'stopped')
    }else assert.match((await next()).error.detail,/tasks\.indicator\.v1/)
    request(5,'effects')
    assert.equal((await next()).value,enabled?1:0)
    await close()
  }
})

test('a private store has a checked identity and no shared profile field',{timeout:8000},async t=>{
  const directory=join(tmpdir(),'sample-private'),exchange=join(tmpdir(),'sample-exchange')
  const storage={version:1,id:'a'.repeat(64),directory,exchange}
  const {request,next,close}=await start(t,ctx=>{
    ctx.register('inspect',()=>[ctx.storage,Object.isFrozen(ctx.storage),Object.hasOwn(ctx,'root')])
  },{permissions:['data.private','data.exchange'],storage})
  request(1,'inspect')
  assert.deepEqual((await next()).value,[storage,true,false])
  await close()
})

test('obsolete, unauthorized or inconsistent storage handshakes never activate a service',{timeout:12000},async t=>{
  const storage={version:1,id:'a'.repeat(64),directory:tmpdir()}
  const code='import {serve} from '+JSON.stringify(sdk)+';try{await serve("sample",1,()=>{})}catch{console.log(JSON.stringify({refused:true}))}'
  for(const hello of [
    {permissions:['data.root'],root:tmpdir()},
    {permissions:[],storage},
    {permissions:['data.private']},
    {permissions:['data.private'],storage:{...storage,version:2}},
    {permissions:['data.private'],storage:{...storage,directory:'relative'}},
    {permissions:['data.private'],storage:{...storage,exchange:tmpdir()}},
    {permissions:['data.exchange'],storage}
  ]){
    const {next,send}=transport(t,code)
    send({api:1,service:'sample',version:1,...hello})
    assert.deepEqual(await next(),{refused:true})
  }
})

test('service discovery and invocation stay on the original request, retain evidence and forward no upstream state',{timeout:8000},async t=>{
  const {send,next,request,close}=await start(t,ctx=>{
    let current
    ctx.register('read',async ({mode},context)=>{
      if(!context.services)return 'unavailable'
      try{
        if(mode!=='stale')current=await context.services.discover('meter',1)
        if(!current)return 'unbound'
        if(!current.supports('read')||!Object.isFrozen(current.operations))throw Error('unexpected grant')
        return await current.call(mode==='extra'?'save':'read',{size:2})
      }catch(e){return {failure:e.code}}
    })
  })
  request(1,'read',{serviceClient:true})
  assert.deepEqual(await next(),{id:1,value:'unavailable'})
  const startCall=(id,mode)=>send({id,method:'sample.read',serviceClient:true,
    params:{mode,task:'forged'},callerScope:'f'.repeat(64),owner:'private'})
  const discover=async id=>{
    const req=await next()
    assert.deepEqual(req,{op:'service',request:id,rpc:req.rpc,service:'meter',version:1})
    return req.rpc
  }
  const binding={service:'meter',version:1,plugin:'north',stamp:'s',activation:'one',instance:'n',operations:['read']}
  startCall(2,'read')
  send({rpc:await discover(2),result:{value:null}})
  assert.deepEqual(await next(),{id:2,value:'unbound'})
  startCall(3,'extra')
  send({rpc:await discover(3),result:{value:binding}})
  assert.deepEqual(await next(),{id:3,value:{failure:'notDispatched'}})
  startCall(4,'stale')
  assert.deepEqual(await next(),{id:4,value:{failure:'notDispatched'}})
  for(const [id,code] of [[5,'writeUnknown'],[6,'serviceProtocol'],[7,null]]){
    startCall(id,'read')
    send({rpc:await discover(id),result:{value:binding}})
    const req=await next()
    assert.deepEqual(req,{op:'service',rpc:req.rpc,request:id,service:'meter',version:1,instance:'n',operation:'read',params:{size:2}})
    send({rpc:req.rpc,result:code?{error:{code}}:{value:0}})
    assert.deepEqual(await next(),{id,value:code?{failure:code}:0})
  }
  await close()
})
