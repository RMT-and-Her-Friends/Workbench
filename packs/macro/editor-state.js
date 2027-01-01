// One writer owns the revision. A timeout leaves the original operation in
// flight: only its receipt can release the next write or apply a staged edit.
const unknown='未能确认上次写入结果。请点「核对保存」查询，暂时不会再次写入。'
const conflict='上次写入已生效，但当前草稿已有新修改。已暂停保存，请点「处理冲突」。'
const external='宏库保存失败。磁盘上的宏库已变更。已暂停自动保存，请点「处理冲突」。'
const failure=(detail,code)=>Object.assign(new Error(detail),{detail,code})

export function editorState({request,uuid,library,onChange,onSaved,report,getBindings,created}){
  let revision,version=0,saved=0,dirty=new Set(),timer,writing,pending,error='',blocked='',recovering=false
  const clean=()=>!pending&&!blocked&&version===saved
  function changed(stepOwner){
    // Only step edits are safe to send incrementally. Once structural edits
    // are present the payload includes ordering, additions and removals too.
    if(stepOwner)dirty?.add(stepOwner)
    else dirty=null
    version++
    clearTimeout(timer)
    if(!blocked)timer=setTimeout(persist,240)
    onChange()
  }
  async function receipt(operationId){
    let status
    try{status=await request('macro.writeStatus',{operationId})}
    catch{return}
    if(status?.state==='failed')throw failure(status.error,status.code)
    if(status?.state==='committed'){
      if(status.current===false||status.value?.requiresReload||
        status.baseRevision!==undefined&&status.baseRevision!==revision||
        status.method&&status.method!==pending.method||status.object&&status.object!=='library'||
        status.revision!==undefined&&status.revision!==status.value?.revision)
        throw failure(conflict,'committedElsewhere')
      return status.value
    }
  }
  async function send(method,params,operationId){
    try{
      const ids=method==='macro.put'&&params.library&&created?.(params.library)
      return await request(method,{...params,...(ids?.length?{created:ids}:{}),operationId,referenceVersion:2})
    }
    catch(e){
      if(!['writeUnknown','operationUsed'].includes(e.code))throw e
      return receipt(operationId)
    }
  }
  async function drain(first){
    if(blocked===external){
      // An operator can restore the exact base on disk and retry. Never
      // substitute a competing revision under the current editor objects.
      if((await request('macro.open',{revisionOnly:true})).revision!==revision)throw failure(blocked)
      blocked=error=''
    }
    while(first||!clean()){
      if(blocked)throw failure(blocked)
      let response
      if(pending)response=receipt(pending.operationId)
      else{
        const operationId=uuid()
        pending={operationId,target:version,apply:first?.apply,method:first?.method??'macro.put'}
        const params=first?.params??(dirty?{updates:[...dirty]}:{library:library()})
        dirty=new Set()
        response=send(pending.method,{revision,...params},operationId)
        first=null
      }
      let result
      try{result=await response}
      catch(e){
        // A definite failure leaves the live library intact. A subsequent
        // save must also include edits made while the failed write ran.
        if(!pending.apply)dirty=null
        pending=null
        if(['macroConflict','committedElsewhere','operationMismatch'].includes(e.code)){
          blocked=e.code==='macroConflict'?external:conflict
          clearTimeout(timer)
        }
        throw e
      }
      if(typeof result?.revision!=='string')throw failure(unknown)
      const {target,apply}=pending
      pending=null
      revision=result.revision
      error=''
      if(apply){
        // Restores, imports and linked edits can replace live objects. Never
        // replay an old plan over newer work, even after a delayed receipt.
        blocked=conflict
        if(version!==target)throw failure(conflict)
        apply(result)
        saved=target+1
        version++
        blocked=''
      }else saved=target
      onSaved(result)
    }
    return true
  }
  function run(first){
    writing=drain(first).catch(e=>{
      const reason=e.detail||(!e.code&&e.message)
      error=blocked||(pending ? reason||unknown : '宏库保存失败。'+(reason||'请重试。'))
      report(error)
      return false
    }).finally(()=>{
      writing=null
      onChange()
    })
    onChange()
    return writing
  }
  function persist(){
    clearTimeout(timer)
    if(recovering)return Promise.resolve(false)
    if(writing)return writing
    if(clean())return Promise.resolve(true)
    return run()
  }
  async function recover(apply){
    if((!blocked&&!pending)||writing||recovering)throw failure('宏库已变化，请重新核对。')
    const target=version
    clearTimeout(timer)
    recovering=true
    onChange()
    let backup
    try{
      const result=await request('macro.backupDraft',{library:library(),sharedIds:getBindings?.().shared})
      if(!result?.id)throw failure('未能确认草稿备份，已取消重载。')
      backup=result.id
      const loaded=await request('macro.open')
      if(!loaded?.library||typeof loaded.revision!=='string')throw failure('未能确认磁盘版本。')
      if(target!==version)throw failure('当前草稿又有修改，请重新备份。')
      apply(loaded.library)
      pending=null
      revision=loaded.revision
      dirty=new Set()
      saved=++version
      blocked=error=''
      onSaved(loaded)
      return backup
    }catch(e){
      if(backup)throw failure('草稿已备份到 macros/versions/'+backup+'。'+(e.detail||'重载失败。'))
      throw e
    }finally{
      recovering=false
      onChange()
    }
  }
  async function stage(method,params,apply){
    if(writing||!clean())throw failure('宏库已变化，请重新核对。')
    if(!await run({method,params,apply}))throw failure(error)
  }
  function saveTriggers(item,triggers,maxRunSeconds,committed,maxInstances,automationTicket){
    const source=library()
    if(!source.items.includes(item))throw failure('宏库已变化，请重新核对。')
    const copy={...item,triggers,maxRunSeconds,maxInstances}
    const draft={...source,items:source.items.map(m=>m===item?copy:m)}
    return stage('macro.put',{library:draft,...(automationTicket?{automationTicket}:{})},()=>{
      item.triggers=triggers
      if(maxInstances===undefined)delete item.maxInstances
      else item.maxInstances=maxInstances
      if(maxRunSeconds===undefined)delete item.maxRunSeconds
      else item.maxRunSeconds=maxRunSeconds
      committed()
    })
  }
  return {
    changed,persist,stage,saveTriggers,recover,
    open(value){revision=value},
    get revision(){return revision},
    get version(){return version},
    get saved(){return clean()&&!writing&&!recovering},
    get writing(){return !!writing||recovering},
    get unknown(){return !!pending&&!writing},
    get confirming(){return recovering||!!pending?.apply&&!!writing},
    get conflict(){return !!blocked&&!writing&&!recovering},
    get external(){return blocked===external},
    get error(){return error}
  }
}

// Send gate transitions in UI order, including revision changes while
// blocked. Only the host starts runs, even when startup has no bindings.
export function triggerGate({request,report,unsupported}){
  let announced=false,retryingReady=false,last,legacy=false,retry,delay=250
  function send(state){
    const ready=!announced
    // Once a readiness request has failed, consume startup while blocked.
    // A retry must not turn a missed startup into a delayed run.
    const suppressStartup=ready&&retryingReady&&(!state.blocked||!!state.macroId)
    announced=true
    request(ready?'macro.ready':'macro.triggerGate',suppressStartup?{revision:state.revision,blocked:true}:state).then(result=>{
      if(ready&&!result?.hostTriggers){
        legacy=true
        clearTimeout(retry)
        unsupported()
      }else if(state===last){
        delay=250
        if(suppressStartup)send(state)
      }
    },error=>{
      if(legacy||!ready&&state!==last)return
      if(ready){
        announced=false
        retryingReady=true
      }
      if(delay===250)report(error)
      if(error.code==='requestFailed'||error.code==='macroConflict')return // A revision conflict needs a new editor state.
      clearTimeout(retry)
      retry=setTimeout(()=>send(last),delay)
      delay=Math.min(10000,delay*2)
    })
  }
  return (revision,blocked,macroId)=>{
    if(legacy||last?.revision===revision&&last.blocked===blocked&&last.macroId===macroId)return
    clearTimeout(retry)
    last={revision,blocked}
    // Older hosts ignore macroId and safely block all automatic starts.
    if(blocked&&macroId)last.macroId=macroId
    send(last)
  }
}
