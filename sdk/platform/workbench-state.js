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

// Only the host build supplies the legacy keys. An installed manifest cannot
// request access to a different plugin's namespace or shared browser storage.
export function migrateWorkspaceStorage(db,id,{keys=[],prefixes=[]}){
  const oldMarker='workbench.migrated.workspace.v2'
  const marker=oldMarker+'.'+id
  if(db.getItem(oldMarker)||db.getItem(marker))return
  const dest='workbench.plugin.'+id.length+':'+id+'.storage.'
  for(const key of Object.keys(db)){
    if(!keys.includes(key)&&!prefixes.some(prefix=>key.startsWith(prefix)))continue
    if(db.getItem(dest+key)===null)db.setItem(dest+key,JSON.stringify(db.getItem(key)))
  }
  db.setItem(marker,'1')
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
