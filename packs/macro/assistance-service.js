// A dialog binds its configuration, requests and cancellation to one provider.
// Each workflow stands alone. Capturing a scene is optional even for repair.
const workflows={
  edit:['宏辅助编辑','macroEditor','editMacro','cancelEditMacro'],
  organize:['录制整理','organizers','organize','cancelOrganize'],
  repair:['定位修复','repairers','repair','cancelRepair']
}

export async function openAssistant(services,feature){
  const [title,describe,run,stop]=workflows[feature]
  const api=await services.discover('ai',1)
  if(!api)throw Error('未启用 AI 服务。')
  if(![describe,run,stop].every(op=>api.supports(op)))
    throw Error('当前 AI 服务未提供完整的'+title+'能力。')
  const settings=await api.call(describe,{})
  if(!settings||feature!=='edit'&&!Array.isArray(settings.plugins))
    throw Error(title+'配置无效。')
  const {base,model}=settings
  return Object.freeze({
    settings,
    execute:data=>api.call(run,{...data,base,model}),
    cancel:id=>api.call(stop,{id}),
    capture:feature==='repair'&&api.supports('repairScene')?data=>api.call('repairScene',data):undefined
  })
}
