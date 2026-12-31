// All catalog producers (initial read, RPC replies and push events) share
// one revision sequence. An old reply must never undo a newer notification.
export function catalogOrder() {
  let latest = 0
  return revision => {
    if (revision == null) return latest === 0
    if (!Number.isSafeInteger(revision) || revision <= latest) return false
    latest = revision
    return true
  }
}

// Remember only which prompts have already been shown. This browser value
// can suppress a prompt, but is never sent to the host as a permission.
export function executionChoices({plugins},presented){
  const seen=new Map()
  try{
    const entries=JSON.parse(presented)
    if(Array.isArray(entries))for(const item of entries)if(item)seen.set(item.name,item.stamp)
  }catch{}
  return plugins.filter(p=>p.pendingReview==='proposed'&&!p.enabled&&p.compatible!==false&&seen.get(p.name)!==p.stamp)
    .map(({name,stamp})=>({name,stamp})).sort((a,b)=>a.name.localeCompare(b.name)).slice(0,32)
}

// A retry can finish only a durable retirement. Never obtain another
// preview as a substitute for the lost receipt of an earlier decision.
export function privateDataManagement(send){
  async function commit(method,offer){
    const {name,owner,operation}=offer
    try{return await send(method,offer)}
    catch(error){
      const receipt=await send('plugins.storage.eraseReceipt',{name,owner,operation}).catch(()=>null)
      if(!receipt)throw error
      return receipt
    }
  }
  return {
    list:()=>send('plugins.storage.retained'),
    async clear({name,owner}){
      const offer=await send('plugins.storage.erasePreview',{name,owner})
      return commit('plugins.storage.erase',offer)
    },
    resume({name,owner,last}){
      return commit('plugins.storage.resumeErase',{name,owner,operation:last.operation})
    }
  }
}

const categories=['storage','configuration']

// The browser is now a read-only historical source. Raw (pre-namespace)
// keys must come from the host's frozen, verified migration rules.
export function legacyWorkspaceValues(db,id,permissions,{keys=[],prefixes=[]}={}){
  const marker='workbench.migrated.workspace.v2'
  const raw=permissions.includes('storage')&&!db.getItem(marker)&&!db.getItem(marker+'.'+id)
  const prefix='workbench.plugin.'+id.length+':'+id+'.'
  const values={storage:new Map(),configuration:new Map()}
  let unreadable=0
  for(const key of Object.keys(db).sort()){
    const value=db.getItem(key)
    if(value===null)continue
    if(raw&&(keys.includes(key)||prefixes.some(p=>key.startsWith(p)))&&!values.storage.has(key))
      values.storage.set(key,value)
    for(const kind of categories){
      if(!permissions.includes(kind)||!key.startsWith(prefix+kind+'.'))continue
      const name=key.slice(prefix.length+kind.length+1)
      try{values[kind].set(name,JSON.parse(value))}
      catch{values[kind].delete(name);unreadable++}
    }
  }
  return {storage:[...values.storage],configuration:[...values.configuration],unreadable}
}

// One host revision covers both permissions. Queue the second write only
// after the first receipt is known, including during lifecycle flushes.
export function workspaceStores(snapshot,require,write){
  let tail=Promise.resolve(),revision=snapshot?.revision
  function open(kind){
    const data=new Map(snapshot?.[kind])
    function commit(op,key,value){
      require(kind)
      const next=tail.then(async()=>{
        require(kind)
        const change={op,kind,key,expected:revision}
        if(kind==='storage'&&snapshot?.entryScope)
          change.entry={scope:snapshot.entryScope,before:data.has(key)?[data.get(key)]:[]}
        if(op==='set')change.value=value
        const receipt=await write(change)
        if(!receipt?.revision)throw Error('缺少工作区保存回执，请重新打开工作区核实。')
        revision=receipt.revision
        if(op==='set')data.set(key,value)
        else data.delete(key)
      })
      tail=next.catch(()=>{})
      return next
    }
    return {
      entries(){require(kind);return structuredClone([...data])},
      get(key){require(kind);return structuredClone(data.get(key)??null)},
      set(key,value){return commit('set',key,structuredClone(value))},
      delete(key){return commit('delete',key)}
    }
  }
  return {configuration:open('configuration'),storage:open('storage')}
}

// Frontend and service discovery may already be useful during a cold scan.
// Tool consumers only receive completed catalogs, including an empty result.
export function toolCatalog(events,current){
  function ready(detail){return detail&&detail.toolsReady!==false}
  function watch(handler,signal){
    const listener=({detail})=>{if(ready(detail))handler(detail)}
    events.addEventListener('catalog',listener,{signal})
    return ()=>events.removeEventListener('catalog',listener)
  }
  return {
    subscribe(fn,signal){
      watch(fn,signal)
      const detail=current()
      if(ready(detail))return detail
    },
    async read(signal){
      signal.throwIfAborted()
      const detail=current()
      if(ready(detail))return detail
      return new Promise((resolve,reject)=>{
        const stop=watch(value=>{
          stop()
          signal.removeEventListener('abort',cancel)
          resolve(value)
        },signal)
        const cancel=()=>{stop();reject(signal.reason)}
        signal.addEventListener('abort',cancel,{once:true})
      })
    }
  }
}
