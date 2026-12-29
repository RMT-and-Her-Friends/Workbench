export const modes = {auto:'自动判断',prompt:'每次询问',writes:'仅写入询问',approve:'始终允许'}
export const sources=Object.create(null),titles=Object.create(null),help=Object.create(null)
const inherited=Object.create(null)
const text=(value,max)=>typeof value==='string'&&value.length<=max?value.trim():''
// The host determines the available domains. A service can describe a set it
// consumes, never add a domain or change the underlying permissions. Fall
// back to the host label when the provider is absent or ambiguous.
export function policyLabels(domains,plugins){
  for(const map of [sources,titles,help,inherited])for(const key of Object.keys(map))delete map[key]
  for(const {id,set,label} of domains){
    const providers=set?plugins.filter(p=>p.enabled&&p.compatible!==false&&
      Object.values(p.runtimeService?.contract?.toolSets??{}).some(grant=>(grant?.set??grant)===set)):[]
    const info=providers.length===1?providers[0].runtimeService.contract.policySources?.[set]:null
    sources[id]=text(info?.label,40)||label
    titles[id]=text(info?.title,40)||sources[id]
    inherited[id]=text(info?.inherited,40)
    help[id]=text(info?.help,320)||'设置「'+label+'」范围内的工具调用权限。'
  }
  help.view='仅用于插件视图调用本插件的工具。自动判断时，本机只读或明确声明无破坏性的本地操作直接执行，其他操作先核对参数。'
  help.global='禁用对所有来源生效。解除后恢复各来源原有策略。插件禁用优先于单个工具的设置。'
}

// A global block masks a source's saved policy without erasing it.
export function scoped(item,source) {
  const access = item.policies?.[source]
  return access ? {...item,...access} : item
}

export function policyOptions(plugin,item,source) {
  const global = source === 'global'
  const owner = item ?? plugin
  const current = global ? owner.globalDeny ? 'deny' : 'inherit' : scoped(owner,source).policy
  const blocked = plugin.globalDeny || item?.globalDeny
  const disabled = !plugin.enabled || (!global && !!blocked)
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
