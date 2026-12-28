// One writer owns the revision. A timeout leaves the original operation in
// flight: only its receipt can release the next write or apply a staged edit.
const unknown='未能确认上次写入结果。请点「核对保存」查询，暂时不会再次写入。'
const conflict='上次写入已生效，但当前草稿已有新修改。已暂停保存，请复制草稿后重新打开宏库核对。'
const failure=detail=>Object.assign(new Error(detail),{detail})

export function editorState({request,uuid,library,onChange,onSaved,report}){
  let revision,version=0,saved=0,dirty=new Set(),timer,writing,pending,error='',blocked=false
  const clean=()=>!pending&&!blocked&&version===saved
  function changed(stepOwner){
    // Only step edits are safe to send incrementally. Once structural edits
    // are present the payload includes ordering, additions and removals too.
    if(stepOwner)dirty?.add(stepOwner)
    else dirty=null
    version++
    clearTimeout(timer)
    timer=setTimeout(persist,240)
    onChange()
  }
  async function receipt(operationId){
    let status
    try{status=await request('macro.writeStatus',{operationId})}
    catch{return}
    if(status?.state==='failed')throw failure(status.error)
    if(status?.state==='committed')return status.value
  }
  async function send(method,params,operationId){
    try{return await request(method,{...params,operationId})}
    catch(e){
      if(e.code!=='writeUnknown')throw e
      return receipt(operationId)
    }
  }
  async function drain(first){
    while(first||!clean()){
      if(blocked)throw failure(conflict)
      let response
      if(pending)response=receipt(pending.operationId)
      else{
        const operationId=uuid()
        pending={operationId,target:version,apply:first?.apply}
        const params=first?.params??(dirty?{updates:[...dirty]}:{library:library()})
        dirty=new Set()
        response=send(first?.method??'macro.put',{revision,...params},operationId)
        first=null
      }
      let result
      try{result=await response}
      catch(e){
        // A definite failure leaves the live library intact. A subsequent
        // save must also include edits made while the failed write ran.
        if(!pending.apply)dirty=null
        pending=null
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
        blocked=true
        if(version!==target)throw failure(conflict)
        apply(result)
        saved=target+1
        version++
        blocked=false
      }else saved=target
      onSaved(result)
    }
    return true
  }
  function run(first){
    writing=drain(first).catch(e=>{
      const reason=e.detail||(!e.code&&e.message)
      error=pending||blocked ? reason||unknown : '宏库保存失败。'+(reason||'请重试。')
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
    if(writing)return writing
    if(clean())return Promise.resolve(true)
    return run()
  }
  async function stage(method,params,apply){
    if(writing||!clean())throw failure('宏库已变化，请重新核对。')
    if(!await run({method,params,apply}))throw failure(error)
  }
  function saveTriggers(item,triggers,maxRunSeconds,committed){
    const source=library()
    if(!source.items.includes(item))throw failure('宏库已变化，请重新核对。')
    const copy={...item,triggers,maxRunSeconds}
    const draft={...source,items:source.items.map(m=>m===item?copy:m)}
    return stage('macro.put',{library:draft},()=>{
      item.triggers=triggers
      if(maxRunSeconds===undefined)delete item.maxRunSeconds
      else item.maxRunSeconds=maxRunSeconds
      committed()
    })
  }
  return {
    changed,persist,stage,saveTriggers,
    open(value){revision=value},
    get revision(){return revision},
    get version(){return version},
    get saved(){return clean()&&!writing},
    get writing(){return !!writing},
    get unknown(){return !!pending&&!writing},
    get confirming(){return !!pending?.apply&&!!writing},
    get conflict(){return blocked&&!writing},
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
    const suppressStartup=ready&&retryingReady&&!state.blocked
    announced=true
    request(ready?'macro.ready':'macro.triggerGate',suppressStartup?{...state,blocked:true}:state).then(result=>{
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
      if(error.code==='ai')return // A revision conflict needs a new editor state.
      clearTimeout(retry)
      retry=setTimeout(()=>send(last),delay)
      delay=Math.min(10000,delay*2)
    })
  }
  return (revision,blocked)=>{
    if(legacy||last?.revision===revision&&last.blocked===blocked)return
    clearTimeout(retry)
    last={revision,blocked}
    send(last)
  }
}
