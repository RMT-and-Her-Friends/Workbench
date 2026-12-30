import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate as tick} from 'node:timers/promises'
import {createTasks} from '../sdk/tasks.mjs'
import {readFileSync} from 'node:fs'
const feed=readFileSync(new URL('../packs/island/window.html',import.meta.url),'utf8').match(/<script id="task-feed">([\s\S]*?)<\/script>/)[1]
const {islandFeed}=await import('data:text/javascript,'+encodeURIComponent(feed+'\nexport {islandFeed}'))
import {createTaskService} from '../sdk/platform/task-service.js'
import {chatExecutor} from '../packs/chat/task-provider.js'
import {macroExecutor} from '../packs/macro/task-provider.js'

test('subscribers receive coalesced immutable snapshots and reuse unchanged history',async()=>{
  const events=new EventTarget(),first=Promise.withResolvers(),reads=[],seen=[]
  const service=createTaskService({events,report:assert.fail,request:async(method,params)=>{
    assert.equal(method,'tasks.snapshot')
    reads.push(params.historyRevision)
    return reads.length===1?first.promise:{revision:3,active:[{id:'new'}],historyRevision:1}
  }})
  const off=service.subscribe(s=>seen.push(s))
  for(const revision of [1,2,3])
    events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision}}))
  first.resolve({revision:1,historyRevision:1,active:[],recent:[{id:'done'}],failures:[]})
  await tick()
  assert.deepEqual(reads,[undefined,1])
  assert.deepEqual(seen.map(s=>s.revision),[0,1,3])
  assert.equal(seen[1].recent,seen[2].recent)
  assert.throws(()=>{seen[2].active[0].id='changed'},TypeError)
  assert.throws(()=>seen[2].recent.pop(),TypeError)
  off()
  await service.refresh()
  assert.equal(seen.length,3)
})

test('provider refreshes retain the host snapshot and only a new revision replaces it',async()=>{
  const events=new EventTarget(),seen=[]
  let revision=1
  const tasks=createTaskService({events,report:assert.fail,request:async()=>({revision,active:[]})})
  const provider=tasks.present('worker',{})
  tasks.subscribe(s=>seen.push(s))
  await tasks.refresh()
  provider.refresh()
  await tasks.refresh()
  revision=2
  await tasks.refresh()
  provider.dispose()
  assert.deepEqual(seen.map(s=>s.revision),[0,1,1,2,2])
  assert.equal(seen[1],seen[2])
  assert.equal(seen[3],seen[4])
  assert.notEqual(seen[2],seen[3])
})

test('a third executor handles only the selected live run, even with a delayed control receipt',async()=>{
  const reports=[],controls=[],late=Promise.withResolvers()
  const service=createTaskService({events:new EventTarget(),report:assert.fail,request:async(method,p)=>{
    if(method==='tasks.control')return p.id==='host-b'?late.promise:p
    const taskId='host-'+p.runId
    assert.notEqual(p.id,p.runId)
    reports.push({...p,id:taskId})
    return {taskId}
  }})
  const files=service.register('file',{
    describe:()=>({name:'同名',kind:'导出',state:'running',canStop:true}),
    control:(job,action)=>controls.push([job.id,action])
  })
  assert.throws(()=>service.register('file',{}))
  const a={id:'a'},b={id:'b'}
  files.update(a)
  files.update(a)
  files.update(b)
  await service.control(reports[0],'stop')
  const pending=service.control(reports[1],'stop')
  await tick()
  files.finish(b,{state:'success'})
  late.resolve({id:'host-b',source:'file',action:'stop'})
  assert.equal(await pending,false)
  assert.deepEqual(controls,[['a','stop']])
  assert.deepEqual(reports.map(r=>r.op),['start','start','finish'])
})

test('native task views only supply local consent and navigation, never state or controls',async()=>{
  const calls=[]
  const service=createTaskService({events:new EventTarget(),report:assert.fail,request:async(method,p)=>calls.push({method,p})})
  const chat=chatExecutor(service,{}),macro=macroExecutor(service,{consent:()=>['review']})
  const job={id:'live',approval:{ticket:'secret'}}
  const record={source:'macro',id:job.id}
  macro.update(job)
  assert.deepEqual(service.prompt(record),['review'])
  macro.finish(job)
  assert.deepEqual(service.prompt(record),[])
  assert.equal(chat.update,undefined)
  assert.equal(await service.control(record,'stop'),false)
  assert.deepEqual(calls,[])
})

test('SDK control is per run, waits for cancellation and keeps earlier natural results',async()=>{
  const reports=[],tasks=createTasks(m=>reports.push(m.params))
  const control=(run,action)=>tasks.handle({method:'notifications/rmt/tasks/control',params:{id:run.id,action}})
  const gate=Promise.withResolvers()
  const a=tasks.start({name:'A',stop:()=>gate.promise})
  const b=tasks.start({name:'A'})
  assert.notEqual(a.id,b.id)
  control(b,'stop')
  assert.equal(reports.length,2)
  control(a,'stop')
  assert.equal(reports.at(-1).state,'stopping')
  assert.equal(reports.at(-1).canStop,false)
  a.finish('success')
  gate.resolve()
  await tick()
  assert.deepEqual(reports.filter(t=>t.id===a.id).map(t=>t.state),['running','stopping','success'])
  b.update({step:5})
  assert.equal(reports.at(-1).step,5)
  b.finish()
  assert.equal(tasks.handle({method:'tools/call',id:1}),false)
})

test('island filters muted sources and sends only display fields, prioritizing approvals',()=>{
  const messages=[]
  const settings={enabled:true,muted:['plugin:quiet'],results:false}
  const publish=islandFeed(data=>messages.push(data),settings)
  const running={id:'a',state:'running',source:'macro',name:'One',canPause:true,indicator:true}
  const approval={id:'b',state:'approval',source:'chat',result:'private',ticket:'secret',owner:'sensitive'}
  publish({active:[running,{...running,id:'c',source:'plugin:quiet'},approval],revision:1,recent:[]})
  const {items,focus}=messages.at(-1)
  assert.equal(focus,'b')
  assert.deepEqual(items.map(t=>t.id),['b','a'])
  assert.equal(items[1].indicator,true)
  assert.doesNotMatch(JSON.stringify(items),/private|secret|sensitive/)
  settings.enabled=false
  publish({active:[running],recent:[],revision:2})
  assert.equal(messages.at(-1),null)
})

test('reconnected UI adds an approval without reporting or controlling the native task twice',async()=>{
  const job={id:'waiting',ticket:'one'},seen=[],requests=[]
  const row={id:job.id,source:'worker',state:'approval',native:true}
  const tasks=createTaskService({events:new EventTarget(),report:assert.fail,request:async method=>{
    requests.push(method)
    if(method==='tasks.snapshot')return {revision:4,active:[row]}
    if(method==='tasks.control')return {dispatched:true}
  }})
  await tasks.refresh()
  const view=tasks.register('worker',{describe:()=>row,control:assert.fail,
    promptKey:job=>job.ticket,prompt:job=>[job.ticket]})
  tasks.subscribe(()=>seen.push(tasks.prompt(row)))
  view.update(job)
  view.update(job)
  assert.deepEqual(seen,[[],['one']])
  assert.ok(await tasks.control(row,'stop'))
  view.finish(job,{state:'stopped'})
  assert.deepEqual(requests,['tasks.snapshot','tasks.control'])
})

test('loss of a native executor is routed once by run and source even after a newer snapshot',async()=>{
  const events=new EventTarget(),seen=[]
  const tasks=createTaskService({events,report:assert.fail,request:async()=>({
    revision:100,historyRevision:100,active:[],recent:[],failures:[]
  })})
  const macro=macroExecutor(tasks,{consent:()=>['stale'],interrupted:id=>seen.push(['macro',id])})
  chatExecutor(tasks,{interrupted:id=>seen.push(['chat',id])})
  macro.update({id:'parent',approval:{ticket:1}})
  await tasks.refresh()
  assert.deepEqual(seen,[])
  const interrupted=[{source:'macro',id:'parent'},{source:'macro',id:'child'},{source:'chat',id:'turn'}]
  for(let i=0;i<2;i++)events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:99,interrupted}}))
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:98,interrupted:[{source:'chat',id:'other'}]}}))
  assert.deepEqual(seen,[['macro','parent'],['macro','child'],['chat','turn'],['chat','other']])
  assert.deepEqual(tasks.prompt({source:'macro',id:'parent'}),[])
})

test('unknown macro start checks the ordered service before deciding a terminal outcome',async()=>{
  const order=[]
  const service=createTaskService({events:new EventTarget(),report:assert.fail,request:async(method,{source,id})=>{
    assert.equal(method,'tasks.lookup')
    assert.equal(source,'macro')
    order.push('lookup:'+id)
    if(id==='settling')return {state:'running',terminal:false}
    return id==='ended'?{state:'success',terminal:true,ms:42}:null
  }})
  const macro=macroExecutor(service,{})
  const running=id=>{order.push('barrier:'+id);return id==='live'}
  assert.deepEqual(await macro.resolveStart('live',running),{state:'running'})
  assert.deepEqual(await macro.resolveStart('settling',running),{state:'checking'})
  assert.deepEqual(await macro.resolveStart('ended',running),{state:'success',terminal:true,ms:42})
  assert.deepEqual(await macro.resolveStart('lost',running),{state:'unknown'})
  assert.deepEqual(order,['barrier:live','barrier:settling','lookup:settling','barrier:ended','lookup:ended','barrier:lost','lookup:lost'])
})

test('presentation uses local correlation but a replaced task never inherits a prompt or a late interruption',async()=>{
  const events=new EventTarget(),seen=[]
  let row={id:'old',runId:'1',source:'alpha',native:true,state:'approval'}
  let revision=1
  const tasks=createTaskService({events,report:assert.fail,request:async()=>({revision,active:[row],recent:[],failures:[]})})
  const view=tasks.present('alpha',{interrupted:id=>seen.push(id),prompt:job=>[job.approval]})
  await tasks.refresh()
  view.prompt({id:'1',approval:'first'})
  assert.deepEqual(tasks.prompt(row),['first'])
  row={...row,id:'new'}
  revision++
  await tasks.refresh()
  assert.deepEqual(tasks.prompt(row),[])
  view.prompt({id:'1',approval:'second'})
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:1,interrupted:[{source:'alpha',id:'1',taskId:'old'}]}}))
  assert.deepEqual(seen,[])
  assert.deepEqual(tasks.prompt(row),['second'])
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:2,interrupted:[{source:'alpha',id:'1',taskId:'new'}]}}))
  assert.deepEqual(seen,['1'])
  assert.deepEqual(tasks.prompt(row),[])
})

test('a UI control goes to the local job only while the host task and callback are still bound',async()=>{
  const calls=[],pending=Promise.withResolvers()
  const tasks=createTaskService({events:new EventTarget(),report:assert.fail,request:async(method,p)=>{
    if(method==='tasks.control'){
      assert.equal(p.id,'public-1')
      return p.action==='pause'?pending.promise:p
    }
    return {taskId:'public-1'}
  }})
  const provider=tasks.register('ui',{describe:()=>({state:'running'}),control:(job,action)=>{calls.push([job.tag,action]);return true}})
  const item={id:'1',tag:'first'}
  provider.update(item)
  const row={source:'ui',id:'public-1',runId:'1',revision:37}
  assert.equal(await tasks.control(row,'stop'),true)
  const old=tasks.control(row,'pause')
  await tick()
  provider.finish(item,{state:'success'})
  provider.update({id:'1',tag:'second'})
  pending.resolve({id:'public-1',source:'ui',action:'pause'})
  assert.equal(await old,false)
  assert.deepEqual(calls,[['first','stop']])
})

test('disposal during UI registration prevents a delayed control from being submitted',async()=>{
  const seen=[],registration=Promise.withResolvers()
  const tasks=createTaskService({events:new EventTarget(),report:assert.fail,request:(method,p)=>{
    seen.push(method)
    if(method==='tasks.report')return registration.promise
    return Promise.resolve(p)
  }})
  const provider=tasks.register('ui',{describe:()=>({state:'running'}),control:assert.fail})
  provider.update({id:'1'})
  const requested=tasks.control({source:'ui',id:'public',runId:'1',revision:4},'stop')
  provider.dispose()
  registration.resolve({taskId:'public'})
  assert.equal(await requested,false)
  assert.deepEqual(seen,['tasks.report'])
})

test('an independent UI executor sharing the service source and number owns its own callback',async()=>{
  const native={id:'host-service',source:'sample',runId:'1',native:true,state:'running'}
  const page={id:'host-page',source:'sample',runId:'1',native:false,state:'running'}
  const reports=[],calls=[],events=new EventTarget()
  const tasks=createTaskService({events,report:assert.fail,request:async(method,p)=>{
    if(method==='tasks.snapshot')return {revision:1,active:[native],recent:[],failures:[]}
    if(method==='tasks.control')return p.id===native.id?{dispatched:true}:p
    reports.push(p.op)
    return {taskId:page.id}
  }})
  await tasks.refresh()
  const job={id:'1'}
  const provider=tasks.register('sample',{
    describe:()=>({name:'page',state:'running',canStop:true}),
    control:(selected,action)=>{calls.push([selected,action]);return true},
    interrupted:assert.fail
  })
  provider.update(job)
  assert.deepEqual(reports,['start'])
  assert.equal(await tasks.control(native,'stop'),true)
  assert.deepEqual(calls,[])
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:1,interrupted:[
    {id:'1',taskId:native.id,source:'sample'}
  ]}}))
  assert.equal(await tasks.control(page,'stop'),true)
  assert.deepEqual(calls,[[job,'stop']])
  provider.finish(job,{state:'stopped'})
  assert.deepEqual(reports,['start','finish'])
})

test('a prompt with an explicit admission cannot be rebound by a newer snapshot',async()=>{
  const first={id:'host-1',source:'sample',runId:'1',native:true,state:'approval'}
  const second={...first,id:'host-2'}
  const tasks=createTaskService({events:new EventTarget(),report:assert.fail,
    request:async()=>({revision:5,active:[second],recent:[first],failures:[]})})
  const view=tasks.present('sample',{prompt:job=>[job.approval]})
  await tasks.refresh()
  view.prompt({id:'1',taskId:first.id,approval:'old'})
  assert.deepEqual(tasks.prompt(second),[])
  view.prompt({id:'1',taskId:second.id,approval:'new'})
  assert.deepEqual(tasks.prompt(second),['new'])
  assert.deepEqual(tasks.prompt(first),[])
})

test('explicit admissions preserve two concurrent prompts with the same local correlation',async()=>{
  const events=new EventTarget(),interrupted=[]
  const a={id:'a',runId:'same',source:'sample',native:true,state:'approval'}
  const b={...a,id:'b'}
  const legacy={id:'same',source:'sample',native:true,state:'error'}
  const tasks=createTaskService({events,report:assert.fail,
    request:async()=>({revision:1,active:[a,b],recent:[legacy],failures:[]})})
  const view=tasks.present('sample',{prompt:job=>[job.approval],
    interrupted:(run,taskId)=>interrupted.push([run,taskId])})
  await tasks.refresh()
  view.prompt({id:'same',approval:'ambiguous'})
  for(const row of [a,b,legacy])assert.deepEqual(tasks.prompt(row),[])
  view.prompt({id:'same',taskId:a.id,approval:'first'})
  view.prompt({id:'same',taskId:b.id,approval:'second'})
  assert.deepEqual(tasks.prompt(a),['first'])
  assert.deepEqual(tasks.prompt(b),['second'])
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:1,interrupted:[
    {id:'same',taskId:a.id,source:'sample'}
  ]}}))
  assert.deepEqual(interrupted,[['same','a']])
  assert.deepEqual(tasks.prompt(a),[])
  assert.deepEqual(tasks.prompt(b),['second'])
  view.forget('same',a.id)
  assert.deepEqual(tasks.prompt(b),['second'])
  view.forget('same',b.id)
  assert.deepEqual(tasks.prompt(b),[])
})

test('isolated clients subscribe and control through the host under one immutable activation',async()=>{
  const events=new EventTarget(),seen=[],deliveries=[]
  const identity={caller:'editor',stamp:'editor-1',callerActivation:'open',providerActivation:'current'}
  const row={id:'owned',source:'service:studio',revision:1,native:true,canStop:true}
  const pending=Promise.withResolvers()
  const service=createTaskService({events,report:assert.fail,request:async(method,p)=>{
    if(method==='tasks.snapshot')return {revision:2,active:[row,{id:'other',result:'private'}],recent:[],failures:[{id:'unknown'}]}
    assert.equal(method,'tasks.client')
    seen.push(structuredClone(p))
    if(p.op==='control')return {dispatched:true}
    if(p.op==='lookup')return {state:'running'}
    return seen.length===1?{revision:1,historyRevision:1,active:[row],recent:[],failures:[],taskSource:row.source}:pending.promise
  }})
  const abort=new AbortController()
  const client=await service.connect({...identity},abort.signal)
  const unsubscribe=client.subscribe(snapshot=>deliveries.push(snapshot))
  const interrupts=[]
  const view=client.present('sample',{interrupted:(id,task)=>interrupts.push([id,task])})
  assert.equal(client.snapshot().taskSource,row.source)
  assert.equal((await view.lookup('run')).state,'running')
  assert.equal(seen.at(-1).params.source,row.source)
  assert.equal(await client.control(row,'stop'),true)
  events.dispatchEvent(new CustomEvent('tasks.changed',{detail:{revision:2,interrupted:[
    {source:row.source,id:'old',taskId:'gone',providerActivation:'retired'},
    {source:row.source,id:'run',taskId:'owned',providerActivation:'current'}
  ]}}))
  assert.deepEqual(interrupts,[['run','owned']])
  await tick()
  assert.ok(seen.length>=4)
  assert.ok(seen.every(({client})=>JSON.stringify(client)===JSON.stringify(identity)))
  assert.ok(deliveries.every(s=>s.active.length===1&&s.active[0].id==='owned'&&!s.failures.length))
  abort.abort()
  const before=deliveries.length
  pending.resolve({revision:2,historyRevision:1,active:[]})
  await tick()
  assert.equal(deliveries.length,before)
  assert.equal(client.snapshot().active.length,0)
  await assert.rejects(view.lookup('run'))
  unsubscribe()
  view.dispose()
})
