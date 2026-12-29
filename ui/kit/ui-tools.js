import {publishCatalog,changePlugin,reviewDisable,request} from './ui-platform.js'
import {h,icon} from '../../sdk/platform/dom.js'
import {pluginViews} from '../../sdk/platform/contributions.js'
import {find,role,notify,detail} from './ui-controls.js'
import {sources,policyLabels,policyOptions} from './ui-source-policy.js'
export {sources as policySources,help as policyHelp,modes as policyModes} from './ui-source-policy.js'

export const catalog = new Map()
let actions = [],discovering=false
export const pluginsByName = new Map()
const refresh = role('tool-refresh'), serversView = role('tool-servers')
const pluginsView = role('plugins'), pluginList = find('.plugin-list')
const toolList = find('.tool-list')
const sourcePicker = role('policy-source')
const sideRefresh = role('side-refresh')
export let servers=[],pendingPolicies=[]
export const savePolicy=params=>reloadTools('tools.policy',params)
export function policyItems(source){
  return actions.filter(item=>source==='global'?!!item.policyKey:item.policyScopes?.includes(source))
}
export function policySelect(plugin,item,source = sourcePicker.value) {
  const select = h('select')
  const {current,disabled,title,options} = policyOptions(plugin,item,source)
  select.dataset.source = source
  select.dataset.role = item ? 'tool-policy' : 'plugin-policy'
  select.ariaLabel = (sources[source] ?? '全局禁用')+' · '+(item ? item.title : plugin.name+' 默认授权')
  if (item) select.dataset.tool = item.name
  else select.dataset.plugin = plugin.name
  select.title = title
  for (const [mode,label] of Object.entries(options)) select.add(new Option(label,mode))
  select.value = current
  select.disabled = disabled
  select.onchange = async () => {
    const mode = select.value
    if (mode === current || !mode || select.disabled || !select.isConnected) return
    select.disabled = true
    await savePolicy({plugin:plugin.name,stamp:plugin.stamp,source,mode,tool:item?.policyKey,definition:item?.definition})
    if (select.isConnected) {
      select.value = current
      select.disabled = disabled
    }
  }
  return select
}

export function policyPanel(source){
  // Legacy decisions can always be retired without a particular workspace.
  // Allowing a specific caller is an explicit setting on its own tab.
  if(source==='legacy')return pendingPolicies.map(rule=>{
    const item=rule.tool&&actions.find(t=>t.plugin===rule.plugin&&t.policyKey===rule.tool&&t.definition===rule.definition)
    const name=rule.tool?item?item.server+' / '+item.rawName:rule.tool:'插件默认授权'
    const discard=h('button','','放弃旧授权')
    discard.onclick=async()=>{
      discard.disabled=true
      await savePolicy({...rule,source:'legacy',keep:[]})
      if(discard.isConnected)discard.disabled=false
    }
    return h('section','',h('div','access-control',h('bdi','',rule.plugin+' · '+name),discard))
  })
  const items=policyItems(source)
  return [...pluginsByName.values()].map(p=>{
    const label=h('bdi','',p.displayName||p.name)
    if(source==='plugins'){
      const b=h('button','',p.enabled?'停用':p.bundled?'启用':'信任并启用')
      b.disabled=!p.enabled&&p.compatible===false
      b.onclick=async()=>{
        if(p.enabled&&await reviewDisable(p.name))return
        b.disabled=true
        reloadTools('plugins.setEnabled',{name:p.name,stamp:p.stamp,enabled:!p.enabled}).finally(()=>b.disabled=false)
      }
      return h('section','',h('div','access-control',label,h('small','',p.version+(p.bundled?' · 预装':' · 第三方')),b),
        h('p','',p.path),!p.bundled&&!p.enabled?h('small','','启用后可随工作台启动，以当前用户权限运行本地程序。请核对声明和权限。'):null)
    }
    const list=items.filter(t=>t.plugin===p.name)
    if(!list.length)return null
    return h('section','',h('div','access-control',label,policySelect(p,undefined,source)),
      ...list.map(t=>h('label','access-control',h('bdi','',t.title||t.rawName),policySelect(p,t,source))))
  }).filter(Boolean)
}

function capabilityNames(value) {
  return Array.isArray(value) ? value.filter(name => typeof name === 'string' && name.trim()) : []
}

function hostDetails(host) {
  const version = typeof host?.version === 'string' ? host.version.trim() : ''
  const names = capabilityNames(host?.capabilities)
  const title = '工作台 '+(version || '版本未知')+(host?.platform?' · '+host.platform.os+' '+host.platform.arch:'')
  if (!names.length) return h('div','',title)
  const details = h('details','host-capabilities',
    h('summary','',icon('down'),title,h('span','',names.length+' 项能力')),
    ...names.map(name => h('code','',name)))
  details.open = !!pluginList.querySelector('.host-capabilities[open]')
  return details
}

function pluginRequirements(p,host) {
  const version = typeof p.requires?.host === 'string' ? p.requires.host.trim() : ''
  const names = capabilityNames(p.requires?.capabilities)
  const lines = []
  if (version) lines.push(h('div','','需要工作台 ',h('bdi','',version)))
  if (names.length) lines.push(h('div','','所需能力　',h('bdi','',names.join('、'))))
  const missingDesktop=capabilityNames(p.platform?.missingOptional)
  if (missingDesktop.length) lines.push(h('div','','缺少可选桌面能力　',h('bdi','',missingDesktop.join('、'))))
  if (p.compatible === false) {
    const reason = typeof p.compatibilityError === 'string' ? p.compatibilityError.trim() : ''
    const available = capabilityNames(host?.capabilities)
    const missing = Array.isArray(host?.capabilities) ? names.filter(name => !available.includes(name)) : []
    const fallback = missing.length ? '缺少能力　'+missing.join('、') : '当前工作台不满足插件要求。'
    lines.push(h('div','server-error','不兼容，无法启用。',reason || fallback))
  }
  return lines
}

function renderPluginViews(plugin,target) {
  return pluginViews(plugin.name,target).map(({title,description,steps})=>{
    const section=h('section','plugin-guide',h('strong','',h('bdi','',title)),
      description?h('div','',description):null,
      steps.length?h('ol','',...steps.map(step=>h('li','',step))):null)
    section.dataset.plugin=plugin.name
    return section
  })
}

export function initTools({tools,toolsReady=true,servers:services,plugins,pluginWarnings,pluginDir,host,policyDomains=[],policyMigration=[]}) {
  pendingPolicies=policyMigration
  discovering=!toolsReady
  actions=tools
  catalog.clear()
  for(const item of tools)catalog.set(item.name,item)
  policyLabels(policyDomains,plugins)
  const selected=sourcePicker.value
  sourcePicker.replaceChildren(...Object.entries({...sources,global:'全局禁用'}).map(([id,label])=>new Option(label,id)))
  if(selected==='global'||Object.hasOwn(sources,selected))sourcePicker.value=selected
  pluginsByName.clear()
  for (const p of plugins) pluginsByName.set(p.name,p)
  servers = services
  const active = plugins.filter(p => p.enabled)
  const warn = text => h('div','server-error',text)
  const summary = pluginsView.querySelector('summary span')
  const warnings = pluginWarnings.length > 0 || plugins.some(p => p.compatible === false || p.warnings.length)
  summary.textContent = active.length+'/'+plugins.length+' 已启用' + (warnings ? ' · 有提示' : '')
  pluginsView.dataset.warning = String(warnings)
  pluginList.replaceChildren(
    hostDetails(host),
    h('div','', '将插件文件夹放入以下目录后刷新列表。',h('code','',pluginDir)),
    ...pluginWarnings.map(warn),
    ...plugins.toSorted((a,b) => a.bundled-b.bundled).map(p => {
      const blocked = !p.enabled && p.compatible === false
      const action = h('button','',p.enabled ? '停用' : blocked ? '不可启用' : p.bundled ? '启用' : '信任并启用')
      action.dataset.role = p.enabled ? 'plugin-disable' : 'plugin-enable'
      action.dataset.plugin = p.name
      action.ariaLabel = action.textContent+' '+p.name
      action.disabled = blocked
      if (!blocked) action.onclick = async () => {
        if(p.enabled&&await reviewDisable(p.name))return
        reloadTools('plugins.setEnabled',{name:p.name,stamp:p.stamp,enabled:!p.enabled})
      }
      const meta = [p.bundled && '预装', p.displayName && p.displayName !== p.name && p.name, p.version].filter(Boolean)
      return h('div','plugin-row',
        h('div','plugin-title',h('bdi','',p.displayName || p.name),h('span','',meta.join(' · ')),p.enabled || blocked ? action : null),
        p.description ? h('div','',p.description) : null,
        ...pluginRequirements(p,host),
        h('code','',p.path),
        p.servers.length ? h('div','plugin-policy',h('bdi','', 'MCP 服务　'+p.servers.join('、')),
          h('span','', '默认授权'),policySelect(p)) : null,
        ...renderPluginViews(p,'plugin.details'),
        ...p.warnings.map(warn),
        p.enabled || blocked ? null : h('div','plugin-title',p.frontend ? warn('请核对界面插件的声明和权限。') : p.servers.length ? warn('启用后，插件会以当前用户权限运行本地程序。请核对声明和权限。') : null,action))
    }))
  renderSidePlugins(plugins,pluginWarnings,host)
}

sideRefresh.onclick = () => refresh.click()

function servicePolicy(s) {
  const mode = s.instance === 'isolated' ? '独立 · 按需启动' : s.instance === 'exclusive' ? '独占' : '共享'
  return s.concurrency ? mode + ' · 并发上限 ' + s.concurrency : mode
}

function renderSidePlugins(plugins,warnings,host) {
  const list = find('#side-plugin-list')
  const opened = new Set([...list.querySelectorAll('details[open]')].map(el=>el.dataset.name))
  find('.side-overview span').textContent = plugins.filter(p=>p.enabled).length+' / '+plugins.length+' 已启用'
  list.replaceChildren(...warnings.map(text=>h('p','',text)))
  for (const p of plugins) {
    const ids = p.servers.map(id => p.bundled || id === p.name ? id : p.name+'/'+id)
    const services = servers.filter(s => ids.includes(s.id))
    const pending=discovering&&services.length>0
    const offline = !pending&&services.some(s=>!s.online)
    const incompatible = p.compatible === false
    const status = h('small','',incompatible ? '不兼容' : !p.enabled ? '已停用' : pending ? '正在加载' : offline ? '离线' : p.warnings.length ? '有提示' : '已启用')
    status.dataset.status = incompatible ? 'warning' : !p.enabled ? 'off' : offline || p.warnings.length ? 'warning' : 'online'
    const header = h('summary','',icon('down'),h('span','',p.displayName || p.name),status)
    const info = h('div','side-info',h('div','',[p.name,p.version].filter(Boolean).join(' · ')))
    if (p.description) info.append(h('div','',p.description))
    info.append(...pluginRequirements(p,host))
    for (const s of services) info.append(h('div','',s.id+' · '+servicePolicy(s)+' · '+(pending ? '正在加载' : s.online ? s.count+' 个工具' : s.error || '离线')))
    for (const detail of p.warnings) info.append(h('div','',detail))
    info.append(...renderPluginViews(p,'plugin.sidebar'))
    const group = h('details','',header,info)
    group.dataset.name = p.name
    group.open = opened.has(p.name)
    list.append(group)
  }
}

export function serverList() {
  const online = servers.filter(s => s.online).length
  const offline = !discovering&&online < servers.length
  serversView.dataset.offline = String(offline)
  serversView.querySelector('summary span').textContent = discovering ? '正在加载工具…' : servers.length ? online + '/' + servers.length + ' 可用' : '暂无服务'
  refresh.querySelector('span').textContent = refresh.disabled ? '正在刷新…' : offline ? '刷新并重连' : '刷新列表'
  find('.server-list').replaceChildren(...servers.map(s => {
    const name = h('bdi','',s.name || s.id)
    const meta = [s.external ? '外部' : '', s.id !== name.textContent ? s.id : '', s.version, servicePolicy(s)].filter(Boolean)
    const row = h('div','server-row',name,h('span','',meta.join(' · ')),h('small','',discovering ? '正在加载' : s.online ? s.count + ' 个工具' : '离线'))
    row.dataset.role = 'tool-server'
    row.dataset.server = s.id
    if(!discovering)row.dataset.online = String(s.online)
    if (!s.online && s.error) row.append(h('div','server-error',s.error))
    return row
  }))
}

refresh.onclick = () => reloadTools()
// Settings and the tool menu can submit changes while a save is in progress.
// Apply changes in order, even when a catalog update replaces the controls.
let reloadQueue = Promise.resolve()
function reloadTools(method='plugins.refresh',params={}) {
  reloadQueue = reloadQueue.then(() => applyReload(method,params))
  return reloadQueue
}
async function applyReload(method,params) {
  refresh.disabled = sideRefresh.disabled = true
  const controls=[pluginList,toolList,...document.querySelectorAll('[data-tool-controls]')]
  for(const el of controls)el.inert=true
  refresh.querySelector('span').textContent = method === 'tools.policy' ? '正在保存…' : '正在刷新…'
  try {
    publishCatalog(await (method==='plugins.setEnabled'?changePlugin(params):request(method,params)))
    if (method !== 'tools.policy' && (!catalog.size || servers.some(s => !s.online))) serversView.open = true
  } catch (error) {
    notify(detail(error))
    return detail(error)
  } finally {
    refresh.disabled = sideRefresh.disabled = false
    for(const el of controls)el.inert=false
    serverList()
  }
}
