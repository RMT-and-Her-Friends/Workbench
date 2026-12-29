// The host owns task records. Only the executor bridge holds live jobs,
// callbacks and one-use approvals. Subscribers see immutable summaries.
export function createTaskService({request,events,report}){
  const listeners=new Set(),providers=new Map()
  const empty=Object.freeze([])
  let current=Object.freeze({revision:0,active:empty,recent:empty,failures:empty,waiting:0,errors:0})
  let wanted=0,reading=false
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
      for(const {id,source} of interrupted){
        const provider=providers.get(source)
        if(!provider?.adapter.interrupted)continue
        provider.live.delete(id)
        try{provider.adapter.interrupted(id)}catch(error){report(error)}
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
    const live=new Map()
    providers.set(source,{live,adapter})
    return {
      dispose(){if(providers.get(source)?.live===live){providers.delete(source);publish()}},
      refresh:publish,
      lookup:id=>request('tasks.lookup',{source,id}),
      prompt(job){
        const prior=live.get(job.id)?.prompt
        if(prior===job.approval)return
        if(job.approval)live.set(job.id,{job,prompt:job.approval})
        else live.delete(job.id)
        if(prior||job.approval)publish()
      },
      forget(id){live.delete(id)},
      rename:(id,name)=>send('rename',{id,name,source}),
      remove:id=>send('remove',{id,source})
    }
  }
  function register(source,adapter){
    if(!source||providers.has(source))throw new Error('任务来源重复')
    const live=new Map()
    providers.set(source,{live,adapter})
    // A UI can contribute buttons or consent for a running service without
    // owning its progress, terminal state or cancellation callback.
    const bound=job=>current.active.some(t=>t.native&&t.id===job.id&&t.source===source)
    function update(job){
      const prior=live.get(job.id)
      if(prior&&prior.job!==job)return
      const info=adapter.describe(job)
      const fingerprint=JSON.stringify(info)
      const prompt=adapter.promptKey?.(job)
      if(prior?.fingerprint===fingerprint&&prior.prompt===prompt)return
      live.set(job.id,{job,fingerprint,prompt})
      if(bound(job)){
        if(!prior||prior.prompt!==prompt)publish()
        return
      }
      send('report',{...info,id:job.id,source,op:prior?'update':'start'})
    }
    function finish(job,outcome){
      if(live.get(job.id)?.job!==job)return
      live.delete(job.id)
      if(bound(job)||current.recent.some(t=>t.native&&t.id===job.id&&t.source===source))return
      send('report',{...adapter.describe(job),...outcome,id:job.id,source,op:'finish'})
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
    const target=provider?.live.get(record.id)
    if(!target&&!record.external&&!record.native)return false
    try{
      const {id,source,action:accepted,dispatched}=await request('tasks.control',{id:record.id,source:record.source,revision:record.revision,action})
      if(dispatched||record.native||record.external)return dispatched===true
      if(source!==record.source||id!==record.id||accepted!==action||provider.live.get(id)?.job!==target.job)return false
      return await provider.adapter.control(target.job,action)
    }catch(error){
      if(record.native||record.external||provider?.live.has(record.id))report(error)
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
      const provider=providers.get(record.source),item=provider?.live.get(record.id)
      return item?provider.adapter.prompt?.(item.job)??[]:[]
    }
  }
}
