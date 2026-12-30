export const modes = {auto:'自动判断',prompt:'每次询问',writes:'仅写入询问',approve:'始终允许'}
export const sources=Object.create(null),titles=Object.create(null),help=Object.create(null)
const inherited=Object.create(null)
const text=(value,max)=>typeof value==='string'&&value.length<=max?value.trim():''
// Only the named package revision may describe a source. Always show
// the caller separately from its presentation label.
export function policyLabels(domains,plugins){
  for(const map of [sources,titles,help,inherited])for(const key of Object.keys(map))delete map[key]
  for(const {id,set,label,caller,callerStamp,service,endpoint,channel} of domains){
    const providers=set&&caller&&callerStamp?plugins.filter(p=>p.enabled&&p.compatible!==false&&
      p.name===caller&&p.stamp===callerStamp&&Object.hasOwn(p.runtimeService?.provides??{},endpoint?.service??service)):[]
    const runtime=providers.length===1?providers[0].runtimeService:null
    const entry=channel&&channel===endpoint?.service?runtime?.channels?.[channel]:runtime
    const info=entry?.contract?.policySources?.[set]
    const name=text(info?.label,40)||label
    const origin=caller+(channel?' / '+channel:'')
    const suffix=caller?' · '+origin:''
    sources[id]=name+suffix
    titles[id]=(text(info?.title,40)||name)+suffix
    inherited[id]=text(info?.inherited,40)
    help[id]=caller?'调用包 '+origin+'（'+label+'）。':''
    help[id]+=text(info?.help,320)||'设置「'+label+'」范围内的工具调用权限。'
  }
  help.view='仅用于插件视图调用本插件的工具。自动判断时，本机只读或明确声明无破坏性的本地操作直接执行，其他操作先核对参数。'
  help.legacy='这些旧授权缺少调用包身份，当前须逐次询问。可在相应调用包的标签页单独设置。放弃旧授权会保留已明确设置的新策略。'
  help.global='禁用对所有来源生效。解除后恢复各来源原有策略。插件禁用优先于单个工具的设置。'
}

// A global block masks a source's saved policy without erasing it.
export function scoped(item,source) {
  const access = item.policies?.[source]
  return access ? {...item,...access} : {...item,blocked:true,approval:true,strict:true}
}

export function policyOptions(plugin,item,source) {
  const global = source === 'global'
  const owner = item ?? plugin
  const current = global ? owner.globalDeny ? 'deny' : 'inherit' : scoped(owner,source).policy
  const blocked = plugin.globalDeny || item?.globalDeny
  const disabled = !plugin.enabled || (!global && (!!blocked||!owner.policies?.[source]))
  const options = global ? {inherit:item ? '跟随插件' : '未禁用',deny:'全局禁用'} :
    item ? {inherit:'继承插件默认',...modes} : {...modes}
  let title = global ? help.global : '工具单项设置优先于插件默认授权。'
  if (item && !global) {
    const spec = scoped(item,source)
    const result = spec.blocked ? '禁用' : spec.confirm === 'question' ? '选择' : inherited[source]&&spec.strict===false ? inherited[source] : source==='view'&&spec.ordinaryView&&spec.strict===false ? '允许' : spec.approval ? '询问' : '允许'
    if (current === 'inherit') options.inherit = '继承 · '+result
    title = '继承插件默认「'+modes[scoped(plugin,source).policy]+'」。'
    if (spec.confirm === 'question') title += '此工具始终需要你回答问题。'
  }
  if (blocked && !global) title = '请先在「全局禁用」中解除禁用。'
  if (!plugin.enabled) title = '启用插件后可设置授权。'
  return {current,disabled,title,options}
}
