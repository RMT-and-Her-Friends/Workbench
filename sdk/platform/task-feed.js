// Each reader has its own cursor and history. A host response under one
// activation must never seed a different reader, even at the same revision.
const empty=Object.freeze([])
const initial=Object.freeze({revision:0,active:empty,recent:empty,failures:empty,waiting:0,errors:0})

export function taskFeed({load,report,accept,signal}){
  const listeners=new Set()
  let current=initial,wanted=0,reading
  const closed=()=>signal?.aborted
  signal?.addEventListener('abort',()=>{listeners.clear();current=initial},{once:true})
  function notify(){
    for(const listener of listeners){
      try{listener(current)}catch(error){report(error)}
    }
  }
  async function drain(){
    do{
      const next=await load({historyRevision:current.historyRevision})
      if(closed())return
      if(current===initial||next.revision>current.revision){
        next.recent??=current.recent
        next.failures??=current.failures
        for(const list of [next.active,next.recent,next.failures]){
          if(Object.isFrozen(list))continue
          list.forEach(Object.freeze)
          Object.freeze(list)
        }
        current=Object.freeze(next)
        accept?.(current)
        notify()
      }
    }while(current.revision<wanted&&!closed())
  }
  function refresh(revision){
    if(closed())return
    if(revision!==undefined){
      if(revision<=current.revision)return
      wanted=Math.max(wanted,revision)
    }
    return reading??=drain().finally(()=>{reading=undefined})
  }
  return {
    notify,refresh,
    changed:revision=>refresh(revision)?.catch(error=>{if(!closed())report(error)}),
    snapshot:()=>current,
    subscribe(fn){
      if(closed())throw Error('任务读取已结束')
      listeners.add(fn)
      fn(current)
      return ()=>listeners.delete(fn)
    }
  }
}
