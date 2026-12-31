// 每份对话串行处理重命名、终态读取和删除。正文始终由对话服务写入。
// The only mutations of a saved revision occur here or on turn admission.
const snapshot=value=>JSON.parse(JSON.stringify(value))
const problem=(code,detail)=>Object.assign(new Error(detail),{code,detail})
const uncertain=()=>problem('writeUnknown','未能确认对话是否已保存。请核对保存结果。')
const conflict=()=>problem('chatConflict','本地和磁盘上的对话已不同，请保留本地副本后重新读取。')
const valid=receipt=>typeof receipt?.revision==='string'&&receipt.revision.length>0

// On-disk fields have no stable key order. Only adopt an exact match to
// the payload that crossed IPC, never the newer, mutable editor object.
function equal(a,b){
  if(a===b)return true
  if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false
  const keys=Object.keys(a)
  return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&equal(a[k],b[k]))
}

export function conversationWrites({request,uuid,record,blocked,report,changed=()=>{}}){
  const writes=new Map(),unsaved=new Set(),pending=new Map(),conflicts=new Set()
  function enqueue(chat,operation){
    const prior=writes.get(chat)
    const wasDirty=unsaved.has(chat)
    const current=(prior?prior.then(operation):operation()).finally(()=>{
      if(writes.get(chat)===current)writes.delete(chat)
      changed(chat,wasDirty!==unsaved.has(chat))
    })
    writes.set(chat,current)
    return current
  }
  function forget(chat){
    unsaved.delete(chat)
    pending.delete(chat)
    conflicts.delete(chat)
  }
  function accept(chat,op,receipt){
    if(!valid(receipt))throw uncertain()
    chat.revision=receipt.revision
    forget(chat)
  }
  function committed(op,revision){
    return {...op.sent,revision}
  }
  async function confirm(chat,op){
    const status=await request('ai.writeStatus',{operationId:op.id})
    if(status?.state==='failed'){
      pending.delete(chat)
      throw problem(status.code,status.error)
    }
    if(status?.state==='committed'){
      if(status.current===false||status.method&&status.method!=='ai.rename'||status.object&&status.object!==chat.id||
        status.baseRevision!==undefined&&status.baseRevision!==(op.sent.revision??'')||
        status.revision!==undefined&&status.revision!==status.value?.revision)throw conflict()
      return accept(chat,op,status.value)
    }
    if(status?.reason==='expired'||status?.reason==='unverified')throw conflict()
    if(status?.state!=='unknown')throw uncertain()
    // Restart or eviction. The read follows the rename in the same service
    // queue. A different payload at a newer revision belongs to a conflict.
    const disk=await request('ai.read',{id:chat.id})
    if(!valid(disk))throw uncertain()
    if(disk.revision===op.sent.revision){
      pending.delete(chat)
      throw problem('notCommitted','已核对磁盘，上次修改未写入，请重试保存。')
    }
    if(!equal(disk,committed(op,disk.revision)))throw conflict()
    accept(chat,op,{revision:disk.revision,interrupted:disk.messages.at(-1)?.interrupted})
  }
  async function rename(chat,op){
    pending.set(chat,op)
    let result
    try{
      result=await request('ai.rename',{id:chat.id,title:op.sent.title,revision:op.sent.revision,operationId:op.id})
    }catch(error){
      if(error.code==='operationMismatch')throw conflict()
      if(!['writeUnknown','operationUsed','hostTimeout','disconnected'].includes(error.code)){
        pending.delete(chat)
        throw error
      }
    }
    if(!valid(result))return confirm(chat,op)
    accept(chat,op,result)
  }
  function commit(chat){
    return enqueue(chat,async()=>{
      try{
        if(conflicts.has(chat))throw conflict()
        const prior=pending.get(chat)
        if(prior){
          await confirm(chat,prior)
          if(equal(snapshot(record(chat)),committed(prior,chat.revision)))return true
        }
        const op={id:uuid(),sent:snapshot(record(chat))}
        await rename(chat,op)
        return true
      }catch(error){
        if(error.code==='chatConflict')conflicts.add(chat)
        unsaved.add(chat)
        report(error)
        return false
      }
    })
  }
  function save(chat){
    if(!blocked(chat))return commit(chat)
  }
  async function ready(chat){
    while(writes.has(chat))await writes.get(chat)
    if(unsaved.has(chat))await save(chat)
    return !writes.has(chat)&&!unsaved.has(chat)
  }
  // Replacing local edits requires an explicit user action. Do not release
  // the revision until preserving the copy and reading the replacement succeed.
  function recover(chat,preserve){
    return enqueue(chat,async()=>{
      try{
        if(!conflicts.has(chat)||blocked(chat))return
        const local=snapshot(record(chat))
        await preserve({local,submitted:pending.get(chat)?.sent})
        const disk=await request('ai.read',{id:chat.id})
        if(!valid(disk)||disk.id!==chat.id||!Array.isArray(disk.messages))throw uncertain()
        if(blocked(chat)||!equal(local,snapshot(record(chat))))throw conflict()
        forget(chat)
        Object.assign(chat,disk)
        return true
      }catch(error){report(error);return false}
    })
  }
  return {
    save,enqueue,forget,ready,recover,
    refresh:chat=>enqueue(chat,async()=>{
      try{
        const disk=await request('ai.read',{id:chat.id})
        if(!valid(disk)||disk.id!==chat.id||!Array.isArray(disk.messages)||
           disk.messages.at(-1)?.status==='streaming')throw uncertain()
        if(!blocked(chat))Object.assign(chat,disk)
        return true
      }catch(error){
        if(!blocked(chat)){
          conflicts.add(chat)
          unsaved.add(chat)
          report(error)
        }
        return false
      }
    }),
    dirty:chat=>unsaved.add(chat),
    saving:chat=>writes.has(chat),
    unresolved:chat=>unsaved.has(chat),
    conflicted:chat=>conflicts.has(chat),
    saved:()=>!writes.size&&!unsaved.size,
    recovery:()=>[...new Set([...unsaved,...writes.keys()])].map(chat=>({chat,submitted:pending.get(chat)?.sent})),
    flush:options=>finishWrites({...options,writes,unsaved,save})
  }
}

// Wait for the current writes, retry unsaved conversations, then check again
// in the same turn. Each workspace is responsible for its own pending work.
export async function finishWrites({flushDrafts,writes,unsaved,deleting,save}){
  await Promise.all(writes.values())
  await Promise.all([...unsaved].map(save))
  return await flushDrafts?.()!==false&&!writes.size&&!unsaved.size&&!deleting?.size
}
