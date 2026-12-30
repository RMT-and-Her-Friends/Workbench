// The host owns task records. Only the executor bridge holds live jobs,
// callbacks and one-use approvals. Subscribers see immutable summaries.
export function createTaskService({request,events,report}){
  const listeners=new Set(),providers=new Map()
  const empty=Object.freeze([])
  let current=Object.freeze({revision:0,active:empty,recent:empty,failures:empty,waiting:0,errors:0})
  let wanted=0,reading=false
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
    for(const listener of listeners){
      try{listener(current)}catch(error){report(error)}
    }
  }
  async function refresh(){
    if(reading)return
    reading=true
    try{
      do{
        const next=await request('tasks.snapshot',{historyRevision:current.historyRevision})
        if(next.revision>current.revision){
          next.recent??=current.recent
          next.failures??=current.failures
          for(const list of [next.active,next.recent,next.failures]){
            if(Object.isFrozen(list))continue
            list.forEach(Object.freeze)
            Object.freeze(list)
          }
          current=Object.freeze(next)
          bindPrompts()
          publish()
        }
      }while(current.revision<wanted)
    }catch(error){report(error)}
    finally{reading=false}
  }
  // A snapshot can overtake its notification or omit old terminal rows.
  // Consume host-confirmed interruptions independently of snapshot coalescing.
  const delivered=new Set()
  events.addEventListener('tasks.changed',({detail:{revision,interrupted}})=>{
    if(interrupted?.length&&!delivered.has(revision)){
      // An interruption for a different service may arrive out of order.
      delivered.add(revision)
      if(delivered.size>256)delivered.delete(delivered.values().next().value)
      for(const {id,source,taskId} of interrupted){
        const provider=providers.get(source)
        if(!provider?.adapter.interrupted||provider.live.get(id)?.wire)continue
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
    if(revision<=current.revision)return
    wanted=Math.max(wanted,revision)
    refresh()
  })
  const send=(method,params)=>request('tasks.'+method,params).catch(report)
  // View contributions enrich a service record. They cannot create a task,
  // supply a cancellation callback or change the executor's terminal state.
  function present(source,adapter){
    if(!source||providers.has(source))throw new Error('任务来源重复')
    const live=new Map(),byTask=new Map()
    providers.set(source,{live,byTask,adapter})
    return {
      dispose(){if(providers.get(source)?.live===live){providers.delete(source);publish()}},
      refresh:publish,
      lookup:(id,taskId)=>request('tasks.lookup',{source,id,...(taskId===undefined?{}:{taskId})}),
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
  function register(source,adapter){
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
        if(providers.get(source)?.live===live){providers.delete(source);publish()}
      },
      update,finish,activity:record=>send('report',{...record,source,op:'activity'}),
      rename:(id,name)=>send('rename',{id,name,source}),
      remove:id=>send('remove',{id,source})
    }
  }
  async function control(record,action){
    const provider=providers.get(record.source)
    const local=run(record),target=provider?.live.get(local)
    const inPage=!record.external&&!record.native
    if(inPage&&!target?.ready)return false
    try{
      if(inPage&&(await target.ready!==record.id||providers.get(record.source)!==provider||provider.live.get(local)!==target))return false
      const {id,source,action:accepted,dispatched}=await request('tasks.control',{id:record.id,source:record.source,revision:record.revision,action})
      if(dispatched||record.native||record.external)return dispatched===true
      if(source!==record.source||id!==record.id||accepted!==action||providers.get(source)!==provider||provider.live.get(local)!==target)return false
      return await provider.adapter.control(target.job,action)
    }catch(error){
      if(record.native||record.external||provider?.live.get(local)===target)report(error)
      return false
    }
  }
  return {
    present,register,control,refresh,
    snapshot:()=>current,
    sources:()=>[...providers].map(([source,{adapter}])=>[source,adapter.label||source]),
    subscribe(fn){listeners.add(fn);fn(current);return ()=>listeners.delete(fn)},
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
}
