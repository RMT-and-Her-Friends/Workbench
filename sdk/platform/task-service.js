// The host owns task records. Only the executor bridge holds live jobs,
// callbacks and one-use approvals. Subscribers see immutable summaries.
import {taskFeed} from './task-feed.js'

export function createTaskService({request,events,report}){
  const providers=new Map(),readers=new Set()
  const feed=taskFeed({load:p=>request('tasks.snapshot',p),report,accept:snapshot=>{
    current=snapshot
    bindPrompts()
  }})
  let current=feed.snapshot()
  const run=record=>record.runId??record.id
  function admission(source,id){
    const rows=current.active.filter(t=>t.native&&t.source===source&&run(t)===id)
    return rows.length>1?null:rows[0]?.id
  }
  function bindPrompts(){
    for(const row of current.active){
      const item=providers.get(row.source)?.live.get(run(row))
      if(row.native&&item?.prompt&&!item.wire&&item.taskId===undefined)item.taskId=admission(row.source,run(row))
    }
  }
  // A view-only change (for example an approval) reuses the exact snapshot.
  // Only the host can advance its revision or replace a record.
  function publish(){
    feed.notify()
    for(const reader of readers)reader.notify()
  }
  // A snapshot can overtake its notification or omit old terminal rows.
  // Consume host-confirmed interruptions independently of snapshot coalescing.
  const delivered=new Set()
  events.addEventListener('tasks.changed',({detail:{revision,interrupted}})=>{
    if(interrupted?.length&&!delivered.has(revision)){
      // An interruption for a different service may arrive out of order.
      delivered.add(revision)
      if(delivered.size>256)delivered.delete(delivered.values().next().value)
      for(const {id,source,taskId,providerActivation} of interrupted){
        const provider=providers.get(source)
        if(!provider?.adapter.interrupted||provider.live.get(id)?.wire||provider.activation&&provider.activation!==providerActivation)continue
        const explicit=provider.byTask?.get(taskId)
        if(explicit){
          if(explicit.job.id!==id)continue
          provider.byTask.delete(taskId)
        }else if(taskId){
          const bound=provider.live.get(id)?.taskId
          const selected=admission(source,id)
          if(bound!==undefined?bound!==taskId:current.revision>=revision&&selected!==undefined&&selected!==taskId)continue
        }
        if(!explicit||provider.live.get(id)?.taskId===taskId)provider.live.delete(id)
        try{provider.adapter.interrupted(id,taskId)}catch(error){report(error)}
      }
    }
    feed.changed(revision)
    for(const reader of readers)reader.changed(revision)
  })
  const direct=(op,params)=>request('tasks.'+op,params)
  const send=(method,params)=>direct(method,params).catch(report)
  // View contributions enrich a service record. They cannot create a task,
  // supply a cancellation callback or change the executor's terminal state.
  function present(source,adapter,ask=direct,activation){
    const send=(op,params)=>ask(op,params).catch(report)
    if(!source||providers.has(source))throw new Error('任务来源重复')
    const live=new Map(),byTask=new Map()
    providers.set(source,{live,byTask,adapter,activation})
    return {
      dispose(){if(providers.get(source)?.live===live){providers.delete(source);publish()}},
      refresh:publish,
      lookup:(id,taskId)=>ask('lookup',{source,id,...(taskId===undefined?{}:{taskId})}),
      prompt(job){
        const index=job.taskId==null?live:byTask
        const key=job.taskId??job.id
        const prior=index.get(key)
        if(prior?.job===job&&prior.prompt===job.approval)return
        if(job.approval)index.set(key,{job,prompt:job.approval,taskId:job.taskId??admission(source,job.id)})
        else index.delete(key)
        if(prior||job.approval)publish()
      },
      forget(id,taskId){
        if(taskId==null)live.delete(id)
        else if(byTask.get(taskId)?.job.id===id)byTask.delete(taskId)
      },
      rename:(id,name)=>send('rename',{id,name,source}),
      remove:id=>send('remove',{id,source})
    }
  }
  function register(source,adapter,ask=direct,activation){
    const send=(op,params)=>ask(op,params).catch(report)
    if(!source||providers.has(source))throw new Error('任务来源重复')
    const live=new Map()
    providers.set(source,{live,adapter})
    // A legacy presenter describes an actual native snapshot row. A matching
    // source and local number alone never turn a page job into a presenter.
    const describesNative=(job,info)=>info.native===true&&current.active.some(
      t=>t.native&&t.id===info.id&&run(t)===job.id&&t.source===source)
    function update(job){
      const prior=live.get(job.id)
      if(prior&&prior.job!==job)return
      const info=adapter.describe(job)
      const fingerprint=JSON.stringify(info)
      const prompt=adapter.promptKey?.(job)
      if(prior?.fingerprint===fingerprint&&prior.prompt===prompt)return
      const item=prior??{job}
      const changed=item.prompt!==prompt
      Object.assign(item,{fingerprint,prompt})
      live.set(job.id,item)
      if(!item.wire&&(item.taskId!==undefined||describesNative(job,info))){
        item.taskId??=info.id
        if(!prior||changed)publish()
        return
      }
      item.wire??=crypto.randomUUID()
      const result=send('report',{...info,id:item.wire,runId:job.id,source,op:item.ready?'update':'start'})
      item.ready??=result.then(receipt=>{
        item.taskId=receipt?.taskId
        if(item.prompt&&live.get(job.id)===item&&providers.get(source)?.live===live)publish()
        return item.taskId
      })
    }
    function finish(job,outcome){
      const item=live.get(job.id)
      if(item?.job!==job)return
      live.delete(job.id)
      if(!item.wire)return
      send('report',{...adapter.describe(job),...outcome,id:item.wire,runId:job.id,source,op:'finish'})
    }
    return {
      dispose(){
        if(providers.get(source)?.live!==live)return
        providers.delete(source)
        if(activation)for(const {wire} of live.values()){
          if(wire)direct('detach',{source,activation,id:wire}).catch(report)
        }
        live.clear()
        publish()
      },
      update,finish,activity:record=>send('report',{...record,source,op:'activity'}),
      rename:(id,name)=>send('rename',{id,name,source}),
      remove:id=>send('remove',{id,source})
    }
  }
  async function control(record,action,ask=direct){
    const provider=providers.get(record.source)
    const local=run(record),target=provider?.live.get(local)
    const inPage=!record.external&&!record.native
    if(inPage&&!target?.ready)return false
    try{
      if(inPage&&(await target.ready!==record.id||providers.get(record.source)!==provider||provider.live.get(local)!==target))return false
      const {id,source,action:accepted,dispatched}=await ask('control',{id:record.id,source:record.source,revision:record.revision,action})
      if(dispatched||record.native||record.external)return dispatched===true
      if(source!==record.source||id!==record.id||accepted!==action||providers.get(source)!==provider||provider.live.get(local)!==target)return false
      return await provider.adapter.control(target.job,action)
    }catch(error){
      if(record.native||record.external||provider?.live.get(local)===target)report(error)
      return false
    }
  }
  // Identity comes from the platform activation. No isolated plugin can
  // supply its own reader, provider binding or permission list.
  async function connect(identity,signal,readable=true){
    const client=Object.freeze({...identity})
    const ask=async(op,params)=>{
      signal.throwIfAborted()
      const result=await request('tasks.client',{client,op,params})
      signal.throwIfAborted()
      return result
    }
    let activation
    const load=async p=>{
      const {providerActivation,...snapshot}=await ask('snapshot',p)
      activation=providerActivation??client.providerActivation
      return snapshot
    }
    const reader=taskFeed({load,signal,report})
    if(readable){
      readers.add(reader)
      signal.addEventListener('abort',()=>readers.delete(reader),{once:true})
      try{await reader.refresh()}catch(error){readers.delete(reader);throw error}
    }
    const source=reader.snapshot().taskSource
    return {
      ...api, snapshot:reader.snapshot,subscribe:reader.subscribe,refresh:()=>reader.refresh(),
      control:(record,action)=>control(record,action,ask),
      acknowledge:({id,count})=>ask('ack',{id,count}).catch(report),
      present:(alias,adapter)=>{
        if(!source||!activation)throw Error('缺少已绑定的任务服务')
        return present(source,adapter,ask,activation)
      },
      register:(name,adapter)=>register(name,adapter,ask,client.callerActivation),
      sources:()=>{
        const s=reader.snapshot()
        const visible=new Set([...s.active,...s.recent,...s.failures].map(t=>t.source))
        return api.sources().filter(([name])=>name===source||visible.has(name))
      }
    }
  }
  const api={
    present,register,control,connect,refresh:()=>feed.refresh()?.catch(report),
    snapshot:feed.snapshot,subscribe:feed.subscribe,
    sources:()=>[...providers].map(([source,{adapter}])=>[source,adapter.label||source]),
    acknowledge:({id,count})=>send('ack',{id,count}),
    actions:(record,context)=>providers.get(record.source)?.adapter.actions?.(record,context)??[],
    attributes:record=>providers.get(record.source)?.adapter.attributes?.(record)??{},
    toolbar(){
      return [...providers].flatMap(([source,{adapter}])=>adapter.toolbar?.(current.active.filter(t=>t.source===source))??[])
    },
    prompt(record){
      const provider=providers.get(record.source)
      const item=provider?.byTask?.get(record.id)??provider?.live.get(run(record))
      if(!item||item.job.id!==run(record))return []
      if(current.revision>0&&!current.active.some(t=>t.id===record.id&&t.source===record.source))return []
      if(record.runId!==undefined&&item.taskId!==record.id)return []
      return provider.adapter.prompt?.(item.job)??[]
    }
  }
  return api
}
