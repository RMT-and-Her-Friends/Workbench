// Runtime-service dependencies belong to frontends. Losing a frontend does
// not implicitly disable a separate runtime in the same package.
export function dependentWorkspaces(live,plugin){
  const provides=plugin.runtimeService?.provides
  const names=[]
  if(provides)for(const [name,item] of live){
    if(name!==plugin.name&&Object.entries(item.requires??{}).some(([id,v])=>{
      const selected=item.required?.get(id)
      return provides[id]===v&&(!selected||
        selected.stamp===plugin.stamp&&selected.activationId===plugin.activationId)
    }))names.push(name)
  }
  if(live.has(plugin.name))names.push(plugin.name)
  return names
}

function freezePage(){
  if(typeof document==='undefined')return ()=>{}
  document.activeElement?.blur()
  const nodes=[document.body,...document.querySelectorAll('dialog[open]')].filter(el=>!el.inert)
  for(const el of nodes)el.inert=true
  return ()=>{for(const el of nodes)el.inert=false}
}

// Both shells use these checks. The shell owns dialogs and presentation,
// while the SDK decides whether it is safe to unmount or exit.
export function createLifecycle(workspaces,{freeze=freezePage,notify=()=>{}}={}){
  let busy=false,closing=false
  async function prepare(names){
    const affected=names.map(name=>workspaces.get(name)).filter(Boolean)
    for(const w of affected){
      const check=w.prepareDisable??w.flush
      if(await check?.call(w)===false)throw Error('工作区暂时无法停用，请先保存。')
    }
    if((await Promise.all(affected.map(w=>w.saved?.()))).includes(false))
      throw Error('仍有未保存的修改，请先保存。')
  }
  async function change(names,commit){
    if(busy)throw Error('正在处理工作区变更，请稍后重试。')
    busy=true
    let restore
    try{
      restore=freeze()
      await prepare(names)
      return await commit()
    }finally{busy=false;restore?.()}
  }
  async function close({post,exit,stopViews,unsaved}){
    if(busy){
      if(!closing)post('close:prompt')
      return false
    }
    busy=true
    const all=[...workspaces.values()]
    let restore,exiting=false,failed=false
    try{
      if((await Promise.all(all.map(w=>w.guardExit?.()))).some(Boolean))return false
      closing=true
      post('close:pending')
      restore=freeze()
      stopViews?.()
      for(const w of all)if(await w.stop?.()===false)return false
      const flushed=await Promise.all(all.map(w=>(w.flush??w.prepareDisable)?.call(w)))
      if(!flushed.includes(false)&&!(await Promise.all(all.map(w=>w.saved?.()))).includes(false)){
        exit()
        exiting=true
        return true
      }
      failed=true
    }catch(error){
      notify(error.detail||error.message)
      failed=closing
    }finally{
      if(!exiting){
        const resume=closing
        closing=busy=false
        restore?.()
        if(resume)for(const w of all){
          try{await w.resume?.()}catch(error){notify(error.message)}
        }
        post('close:prompt')
      }
    }
    if(failed){
      const results=await Promise.allSettled(all.map(async w=>w.failure?.()))
      const message=results.find(r=>r.status==='fulfilled'&&r.value)?.value
      if(unsaved)unsaved(message)
      else notify(message||'仍有未保存的内容，已取消退出。')
    }
    return false
  }
  return {prepare,change,close,get closing(){return closing}}
}
