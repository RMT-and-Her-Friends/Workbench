// A connection's stream contains editor jobs, temporary pickers and tasks
// restored without a matching editor item. Parentage is trace metadata. It
// cannot identify which collection owns a run or whether it is still live.
export function macroRuns(){
  const live=new Map(),latest=new WeakMap()
  let picker
  const all=()=>[...live.values()]
  const byId=id=>live.get(id)
  const current=job=>!!job&&live.get(job.id)===job
  const editor=id=>{
    const job=byId(id)
    return job&&!job.unbound?job:undefined
  }
  const active=item=>{
    if(picker&&picker.item===item)return picker
    const job=latest.get(item)
    return current(job)?job:undefined
  }
  function admit(run){
    if(!run.id||live.has(run.id))throw Error('运行编号已在使用。')
    let resolve
    const done=new Promise(settle=>{resolve=settle})
    const job={...run,done,resolve}
    live.set(job.id,job)
    return job
  }
  function canAttach(start,item,revision){
    return !start.parentId&&item?.kind==='macro'&&start.macroId===item.id&&
      start.revision===revision&&!active(item)
  }
  function register({id,item,pick,trigger,debug}){
    if(!pick&&(!item||active(item)))throw Error('宏已有运行实例。')
    if(pick&&picker)throw Error('已有选择操作。')
    const prefix=trigger?item.name+' · '+trigger.label+' · ':debug?'调试 · ':''
    const job=admit({id,item,pick,trigger,prefix,events:new Map(),shortcut:'Esc 停止'})
    if(debug){
      job.debug={state:'starting'}
      job.expanded=true
    }
    if(pick)picker=job
    else latest.set(item,job)
    return job
  }
  function background(data){
    if(!data.id||byId(data.id))return
    return admit({id:data.id,name:data.name,macroId:data.macroId,parentId:data.parentId,
      traceId:byId(data.parentId)?.traceId||data.traceId||data.parentId,unbound:true,started:true})
  }
  function settle(job,error,stopped,outcome){
    if(!current(job))return false
    live.delete(job.id)
    job.approval=null
    job.stopping=false
    delete job.sessionPreview
    if(job.pick){
      if(picker===job)picker=undefined
      job.resolve(error||stopped?null:job.options)
    }else{
      job.state=stopped?'stopped':error?'error':outcome?.unresolvedEffects>0?'unresolved':outcome?.ignoredFailures>0?'ignored':'success'
      for(const event of job.events?.values()??[]){
        if((stopped||error)&&['running','approval','queued'].includes(event.step.state))
          event.step={...event.step,state:job.state}
      }
      delete job.children
      delete job.current
      job.resolve()
    }
    return true
  }
  function updatePause({id,state,revision}){
    const job=byId(id)
    if(!job||job.debug||job.pick||!Number.isSafeInteger(revision)||revision<=(job.pauseRevision||0))return
    job.pauseRevision=revision
    job.pauseState=state==='running'?null:state
    if(state==='paused'){
      job.approval=null
      job.deciding=false
    }
    return job
  }
  return {register,background,canAttach,active,all,byId,editor,current,settle,updatePause,
    attached:()=>all().filter(job=>!job.unbound),
    hasUnbound:item=>all().some(job=>job.unbound&&job.macroId?.split(':')[0]===item.id),
    get picker(){return picker},get busy(){return live.size>0},
    record:item=>latest.get(item),forget:item=>!active(item)&&latest.delete(item)}
}

// Request cancellation and stopping a run are separate operations. Each
// late reply must still belong to the exact object that issued the request.
export function runControls(runs,{request,changed,warn}){
  async function pause(job,paused){
    if(!runs.current(job)||!job.started||job.debug||job.pick||job.stopping||job.pausePending)return
    job.pausePending=true
    changed(job)
    try{await request('macro.pause',{id:job.id,paused})}
    catch(error){if(runs.current(job)&&!job.stopping)warn(error)}
    finally{
      job.pausePending=false
      if(runs.current(job))changed(job)
    }
  }
  async function cancel(candidates,method,params){
    const targets=candidates.filter(job=>runs.current(job)&&!job.stopping)
    if(!targets.length)return
    for(const job of targets)job.stopping=true
    changed(...targets)
    if(!targets.some(job=>job.started))return
    try{await request(method,params)}
    catch(error){
      const remaining=targets.filter(runs.current)
      if(!remaining.length)return
      for(const job of remaining)job.stopping=false
      changed(...remaining)
      warn(error)
    }
  }
  return {pause,stop:job=>cancel([job],'macro.stop',{id:job?.id}),
    stopAll:()=>cancel(runs.all(),'macro.stopAll',{})}
}

// A missing launch receipt never permits starting a second execution.
export async function resolveLaunch(job,{current,signal,lookup,changed,complete,
  wait=()=>new Promise(resolve=>setTimeout(resolve,1000))}){
  const live=()=>!signal.aborted&&current(job)
  if(!live())return
  job.checking=true
  changed(job)
  while(live()){
    let result
    try{result=await lookup(job.id)}catch{/* no evidence yet */}
    if(!live())return
    if(!result||result.state==='checking'){
      await wait()
      continue
    }
    job.checking=false
    switch(result.state){
      case 'running':return changed(job)
      case 'success':return complete(job,null,false,result)
      case 'stopped':return complete(job,null,true,result)
      case 'skipped':
      case 'error':return complete(job,result.result||'执行失败。',false,result)
      default:return complete(job,'本次运行已不在执行中，无法确认结果。请核对日志。')
    }
  }
}
