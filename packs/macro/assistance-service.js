// One dialog, one macro service activation. Only that service knows where
// to obtain a proposal and how to turn a reviewed choice into an edit.
const titles={edit:'宏辅助编辑',organize:'录制整理',repair:'定位修复'}

export function samePreview(a,b){
  if(a===b)return true
  if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false
  const keys=Object.keys(a)
  return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&samePreview(a[k],b[k]))
}

export async function openAssistant(services,purpose){
  const title=titles[purpose]
  if(!title)throw Error('未知辅助方式。')
  const api=await services.discover('macro',1)
  if(!api)throw Error('未启用宏服务。')
  if(!['advisors','suggest','adoptSuggestion','cancelSuggestion'].every(op=>api.supports(op)))
    throw Error('当前宏服务未提供完整的'+title+'能力。')
  const local=await api.call('advisors',{id:crypto.randomUUID(),purpose})
  if(!Array.isArray(local?.plugins))throw Error(title+'配置无效。')
  const settings={plugins:[...local.plugins]}
  const external=new Set()
  if(['externalAdvisors','prepareSuggestion','sendSuggestion'].every(op=>api.supports(op))){
    try{
      const {plugins}=await api.call('externalAdvisors',{id:crypto.randomUUID(),purpose})
      if(!Array.isArray(plugins)||!plugins.every(p=>p.id&&p.plugin&&p.destination&&typeof p.images==='boolean'))
        throw Error('接收方信息不完整。')
      for(const p of plugins)external.add(p.id)
      settings.plugins.push(...plugins)
    }catch{
      settings.unavailable='外部辅助不可用，请检查辅助插件和模型连接的选择。'
    }
  }
  const sources=new Map(settings.plugins.map(p=>[p.id,p]))
  if(sources.size!==settings.plugins.length)throw Error(title+'提供方重复。')
  const pending=new Map()
  async function execute(data){
    const {id,provider}=data
    const source=sources.get(provider)
    if(!source||pending.has(id))throw Error('提供方或请求已变化，请重新选择。')
    if(!source.images&&(data.frames?.length||data.image))throw Error('此插件不接收截图。')
    const current={control:new AbortController()}
    const {signal}=current.control
    const remote=external.has(provider)
    pending.set(id,current)
    try{
      let result
      if(remote){
        const prepared=await api.call('prepareSuggestion',{...data,purpose},{signal})
        if(pending.get(id)!==current)throw Error('请求已取消。')
        const ticket=prepared?.review?.ticket
        if(!ticket||typeof ticket!=='string')throw Error('未获得本次发送预览，请重新核对。')
        result=await api.call('sendSuggestion',{ticket},{signal})
      }else result=await api.call('suggest',{...data,purpose},{signal})
      if(pending.get(id)!==current)throw Error('请求已取消。')
      const {ticket,...preview}=result
      if(!ticket){
        pending.delete(id)
        return preview
      }
      return {...preview,adopt:async selection=>{
        if(pending.get(id)!==current||current.used)throw Error('本次预览已失效。')
        current.used=true
        try{
          const accepted=await api.call('adoptSuggestion',{id,ticket,selection},{signal})
          if(pending.get(id)!==current)throw Error('请求已取消。')
          return accepted
        }finally{if(pending.get(id)===current)pending.delete(id)}
      }}
    }catch(error){
      if(pending.get(id)===current){
        pending.delete(id)
        if(remote)await api.call('cancelSuggestion',{id}).catch(()=>{})
      }
      throw error
    }
  }
  return Object.freeze({
    settings,execute,
    cancel(id){
      pending.get(id)?.control.abort()
      pending.delete(id)
      return api.call('cancelSuggestion',{id})
    },
    capture:purpose==='repair'&&api.supports('captureSuggestion')?data=>api.call('captureSuggestion',data):undefined
  })
}
