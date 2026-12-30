// Only the selected service receives a credential. The UI retains the
// identity of an unfinished edit so it can check it again after a restart.
const required=['connections','activity','saveConnection','removeConnection','writeStatus']
const unsettled={state:'unknown'}
export async function openConnections(service,storage,uuid=()=>crypto.randomUUID()){
  if(!service||!required.every(op=>service.supports(op)))throw Error('请先启用并选择支持连接管理的模型服务。')
  const {store,connections,primary,revision}=await service.call('connections',{})
  if(!store||!service.providerName)throw Error('无法核对当前模型服务。')
  const key='pending-'+encodeURIComponent(service.providerName)+'-'+store
  const pending=()=>{
    const record=storage.get(key)
    return record?.provider===service.providerName&&record.store===store?record:null
  }
  async function clear(record){
    if(pending()?.operationId===record.operationId)await storage.delete(key)
  }
  async function check(){
    const p=pending()
    if(!p)return null
    let status
    try{status=await service.call('writeStatus',{operationId:p.operationId})}
    catch{return unsettled}
    if(status.state!=='failed'&&!(status.state==='committed'&&status.object==='connections'&&
      status.method===p.method&&status.baseRevision===p.revision))return unsettled
    await clear(p)
    return status
  }
  async function write(draft,requests){
    if(storage.get(key))throw Error('请先核对未完成的连接修改。')
    const operationId=uuid(),method=draft.profile?'save':'remove'
    const record={operationId,provider:service.providerName,store,revision,method}
    await storage.set(key,record)
    try{
      const result=await service.call(method+'Connection',{...draft,operationId,revision,stop:requests.map(t=>t.token)})
      if(!result?.revision)return await check()
    }catch(e){
      if(['notDispatched','activityChanged','connectionChanged','model'].includes(e.code)){
        await clear(record)
        return {state:'failed',code:e.code}
      }
      return await check()
    }
    await clear(record)
    return {state:'committed',current:true}
  }
  return {provider:service.providerName,connections,primary,revision,pending,check,write,
    async acknowledge(record){await clear(record)},
    async activity(id){return (await service.call('activity',{id})).requests}}
}

function endpoint(s){
  let url
  try{url=new URL(s)}catch{throw Error('请填写完整的服务地址。')}
  const authority=s.match(/^https?:\/\/([^/]+)/i)?.[1]?.toLowerCase()
  if(!authority||authority.includes('@')||authority.endsWith(':')||/[\\?#\s]/.test(s)||url.port==='0'||
     url.username||url.password||url.protocol!=='https:'&&
     !(url.protocol==='http:'&&['127.0.0.1','localhost','[::1]'].includes(url.hostname)&&
       (authority===url.hostname||authority.startsWith(url.hostname+':'))))
    throw Error('请使用 HTTPS 或本机回环 HTTP 地址，不含凭据、查询或片段。')
  return url.href.replace(/\/+$/,'')
}
export function validateDraft({profile,credential,primary},previous){
  const base=endpoint(profile.base)
  if(!profile.label||!profile.models.length||profile.models.some(m=>!m.name)||
     new Set(profile.models.map(m=>m.name)).size!==profile.models.length||
     !profile.models.some(m=>m.name===profile.defaultModel))
    throw Error('请填写连接名称、互不重复的模型名，并指定默认模型。')
  if(!profile.enabled&&primary)throw Error('已停用的连接不能设为默认。')
  if(credential.mode==='keep'&&(!previous||previous.base!==base))
    throw Error('修改服务地址后须重新输入凭据或明确选择无密钥。')
  if(credential.mode==='replace'&&!/^[!-~]+$/.test(credential.value))
    throw Error('请填写密钥，不能包含空格和换行。')
  profile.base=base
}

// This preview reduces surprises. The service checks the exact set again
// with the current selection and credentials immediately before committing.
export function affected(requests,before,draft,hasKey){
  if(!before)return []
  if(!draft||!draft.profile.enabled||before.base!==draft.profile.base||
     draft.credential.mode==='replace'||draft.credential.mode==='none'&&hasKey)return requests
  return requests.filter(r=>{
    const a=before.models.find(m=>m.name===r.model)
    const b=draft.profile.models.find(m=>m.name===r.model)
    return !a||!b||a.images!==b.images||a.tools!==b.tools
  })
}
