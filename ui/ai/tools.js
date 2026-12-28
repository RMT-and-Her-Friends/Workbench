import {catalogOrder} from '../workbench-state.js'
import {reviewDisable} from '../updates.js'
import {h,icon} from '../dom.js'
import {request,runtimeEvents} from '../protocol.js'
import {sessionButton} from '../session-view.js'
import {setUIContributions,pluginViews} from '../contributions.js'
import {find,role,notify,detail} from './controls.js'
import {dismissOverlay} from '../views/sidebars.js'
import {macroToolSteps} from '../macro/action-links.js'
import {editSelection,presetGroups,toggleSelection} from './tool-selection.js'
import {sources,help,scoped,policyOptions,migrationDialog} from './source-policy.js'

const labels = {
  queued:'排队中', approval:'等待确认', running:'执行中', success:'已完成',
  denied:'已拒绝', error:'失败', stopped:'已停止',
}
const catalog = new Map()
let presets = new Map(), bundled = []
let macroFlows = []
const pluginsByName = new Map()
const preferences = new WeakMap()
// A failed revoke must survive switching chats and toggling tools back on.
// Each chat has at most one outstanding revoke, or null to retry on send.
const revocations = new WeakMap()
const expanded = new WeakSet()
// Keep raw results out of conversation JSON and future prompts.
const receipts = new WeakMap()
const groups = {basic:'基础', data:'数据处理', files:'文件', http:'网络请求', terminal:'终端', desktop:'窗口与取色', input:'键鼠输入', vision:'图像识别', ocr:'文字识别 · OCR', uia:'控件树', conversation:'任务协作', skill:'技能 · 模型可按需读取正文，工具需单独授权', external:'外部工具 · 手动选择'}
const impact = {
  calculate:'将在本机计算表达式并发送结果',
  get_current_time:'将把当前时间发送给模型',
  wait:'将等待指定时间后继续',
  update_plan:'将更新本次对话的任务计划',
  read_file:'将发送文件正文',
  view_image:'选择「读取并发送」会将本机图片发送给支持视觉的模型',
  list_directory:'将发送当前目录中的名称和类型',
  write_file:'将在本机新建文件，不覆盖已有文件。将发送创建结果',
  append_file:'将向文件末尾追加文本',
  file_info:'将检查文件或目录是否存在并发送基本信息',
  create_directory:'将在本机新建目录',
  copy_path:'将复制文件或目录，目标不可已存在',
  move_path:'将移动或重命名文件或目录，目标不可已存在',
  recycle_path:'将把指定文件或空目录移到系统回收站',
  run_program:'将启动指定的本机程序，参数可改变系统。选择等待时将发送输出和退出码',
  http_request:'将向目标地址发送请求，并把响应正文发送给模型。请核对完整地址、请求头和正文',
  process_exists:'将检查指定进程是否正在运行',
  list_processes:'进程名称可能包含隐私信息。选择「列出并发送」会将查询结果发送给模型',
  close_process:'将请求关闭目标进程的窗口，请先保存工作',
  key_state:'仅读取指定按键的当前状态',
  export_screenshot:'将截取指定范围并写入新文件或替换剪贴板，截图本身不会发送给模型',
  find_combination:'将在同一帧内组合查找，发送各目标的匹配结果和坐标',
  read_control:'选择「读取并发送」会将控件内容发送给模型',
  set_control_state:'将改变目标控件的勾选或选择状态，请确认目标与操作',
  read_clipboard:'剪贴板可能含有敏感信息。选择「读取并发送」会将文本发送给模型',
  clipboard_has_text:'只发送剪贴板是否有文本，不发送正文',
  write_clipboard:'将替换系统剪贴板的内容',
  clear_clipboard:'将清空系统剪贴板的内容',
  window_exists:'将检查指定标题的窗口是否存在',
  get_window_info:'将获取窗口位置、尺寸和状态',
  move_window:'将移动指定窗口',
  resize_window:'将修改窗口尺寸',
  minimize_window:'将最小化窗口',
  maximize_window:'将最大化窗口',
  restore_window:'将还原窗口',
  set_window_topmost:'将修改窗口置顶状态',
  close_window:'将请求关闭窗口，请确认未保存的工作',
  edit_file:'将在原文件中替换唯一匹配的文本。将发送修改结果',
  search_files:'将搜索此目录及子目录，发送匹配路径、行号和文本片段',
  run_command:'将以当前用户权限运行 Windows PowerShell 并发送输出和退出码。命令可以修改文件和访问网络，停止无法撤销已生效的更改',
  list_windows:'将发送可见窗口的标题、标识和尺寸',
  list_controls:'控件名称可能包含隐私信息。选择「列出并发送」会把控件树中的名称、标识和状态等信息发送给模型',
  find_control:'选择「查找并发送」会把匹配控件的名称、标识和状态等信息发送给模型',
  invoke_control:'将执行目标控件的默认操作，可能提交数据或更改应用状态。请核对目标控件',
  set_control_value:'将写入目标控件并替换原有内容。请核对控件和写入内容',
  focus_window:'将切换到目标窗口并发送切换结果',
  get_pixel_color:'在本机读取目标窗口像素，仅发送坐标和颜色',
  find_color:'在本机搜索目标窗口画面，仅发送匹配结果，不发送图片',
  capture_window:'仅截取目标窗口的客户区。选择「截图并发送」会将图片发送给支持视觉的模型',
  click_window:'向目标窗口发送点击操作，默认为左键单击',
  screen_mouse:'按屏幕坐标操作真实鼠标，支持桌面和跨窗口拖动',
  press_key:'向目标窗口发送按键并释放',
  key_chord:'将向当前焦点控件发送组合键，可能触发快捷操作',
  type_text:'向目标窗口输入文字，请核对目标和内容',
  move_mouse:'向目标窗口发送鼠标移动操作',
  scroll_mouse:'将在指定位置滚动鼠标滚轮',
  drag_mouse:'将按住鼠标键从起点拖至终点，再释放',
  input_sequence:'将按顺序执行以上全部步骤。停止时会尝试释放按键，已经生效的操作无法撤销',
  find_image:'将在本机比对模板，只发送匹配位置和分数',
  find_images:'将用同一帧画面比对多个模板，只发送各模板的匹配结果',
  find_color_pattern:'将在本机搜索多点颜色，只发送匹配结果',
  list_ocr_languages:'将发送本机可用的 OCR 语言和默认语言',
  read_text:'在本机识别。选择「识别并发送」会把文字与行框发送给模型，图片留在本机',
  find_text:'在本机识别。选择「查找并发送」会把匹配文字和位置发送给模型，图片留在本机',
}
const menu = find('#tool-menu'), toggle = role('tool-toggle'), manage = role('tool-manage')
const refresh = role('tool-refresh'), serversView = role('tool-servers')
const pluginsView = role('plugins'), pluginList = find('.plugin-list')
const toolList = find('.tool-list')
const selection = find('.tool-selection'), selectAll = role('tool-select-all'), clear = role('tool-clear')
const sourcePicker = role('policy-source')
for (const [value,label] of Object.entries({...sources,global:'全局禁用'})) sourcePicker.add(new Option(label,value))
const migration = migrationDialog(role('policy-review'),params => reloadTools('ai.policy',params))
export const policyLibrary = migration.library
role('tool-done').onclick = () => { menu.hidePopover(); composer.focus() }
const sideTools = find('#chat-tool-list'), sideSearch = role('chat-tool-search')
const sideManage = role('side-tool-manage'), sideRefresh = role('side-refresh')
const sideChecks = new Map()
const composer = role('composer'), hints = role('skill-hints')
let manualSkills = [], lastQuery
let servers = [], changed = false, currentChat, currentBusy
let draft = {enabled:false, names:[]}

// Each unsent conversation has its own ephemeral selection. Restored text
// always starts with tools off, just like reopened history.
export function switchDraftTools(owner) {
  draft = options(owner)
}

function options(chat) {
  if (!chat) return draft
  if (!preferences.has(chat)) preferences.set(chat,{enabled:false, names:[]})
  return preferences.get(chat)
}

function policySelect(plugin,item,source = sourcePicker.value) {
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
    await reloadTools('ai.policy',{plugin:plugin.name,stamp:plugin.stamp,source,mode,tool:item?.policyKey,definition:item?.definition})
    if (select.isConnected) {
      select.value = current
      select.disabled = disabled
    }
  }
  return select
}

// Show only macro dependencies, including submacros and monitoring probes.
export function macroPolicies(steps,items) {
  const used = new Set()
  const tools = [...catalog.values(),...macroOnly]
  for (const n of macroToolSteps(steps,items)) {
    const candidates = n.kind === 'flow' ? macroFlows : tools
    const spec = candidates.find(t => t.plugin === n.plugin && t.server === n.server && t.rawName === n.rawName)
    if (!spec || spec.group === 'skill' || spec.group === 'conversation') continue
    used.add(spec)
  }
  return [...used].map(item => {
    const access = scoped(item,'macro')
    const status = access.blocked ? '全局禁用' : access.strict ? '要求逐次询问，无法自动化' : '保存时核对'
    const row = h('label','mt-policy',h('span','',item.title),h('small','',status))
    row.title = item.plugin+' / '+item.rawName
    return row
  })
}

export function policyPanel(source){
  const items=[...catalog.values(),...macroOnly,...macroFlows]
  return [...pluginsByName.values()].map(p=>{
    const label=h('bdi','',p.displayName||p.name)
    if(source==='plugins'){
      const b=h('button','',p.enabled?'停用':p.bundled?'启用':'信任并启用')
      b.disabled=!p.enabled&&p.compatible===false
      b.onclick=()=>{
        if(p.enabled&&reviewDisable(p.name))return
        b.disabled=true
        reloadTools('ai.plugin',{name:p.name,stamp:p.stamp,enabled:!p.enabled}).finally(()=>b.disabled=false)
      }
      return h('section','',h('div','access-control',label,h('small','',p.version+(p.bundled?' · 预装':' · 第三方')),b),
        h('p','',p.path),!p.bundled&&!p.enabled?h('small','','启用后可随工作台启动，以当前用户权限运行本地程序。'):null)
    }
    const list=items.filter(t=>t.plugin===p.name&&t.group!=='skill'&&
      (source!=='chat'||!t.flow&&!t.macro?.macroOnly)&&
      (source!=='view'||t.group==='external'&&!t.flow&&!t.macro?.macroOnly)&&
      (source==='chat'||t.group!=='conversation'))
    if(!list.length)return null
    return h('section','',h('div','access-control',label,policySelect(p,undefined,source)),
      ...list.map(t=>h('label','access-control',h('bdi','',t.title||t.rawName),policySelect(p,t,source))))
  }).filter(Boolean)
}

let macroOnly=[]
function capabilityNames(value) {
  return Array.isArray(value) ? value.filter(name => typeof name === 'string' && name.trim()) : []
}

function hostDetails(host) {
  const version = typeof host?.version === 'string' ? host.version.trim() : ''
  const names = capabilityNames(host?.capabilities)
  const title = '工作台 '+(version || '版本未知')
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

const acceptCatalog = catalogOrder()
export function initTools({tools,flows=[],servers:services,plugins,pluginWarnings,pluginDir,host,catalogRevision,policyMigration=[]}) {
  if (!acceptCatalog(catalogRevision)) return
  macroFlows = flows
  setUIContributions(plugins)
  catalog.clear()
  macroOnly=tools.filter(item=>item.macro?.macroOnly===true)
  for (const item of tools) if(item.macro?.macroOnly!==true) catalog.set(item.name,item)
  presets = presetGroups(catalog.values())
  bundled = [...presets.values()].flat()
  pluginsByName.clear()
  for (const p of plugins) pluginsByName.set(p.name,p)
  servers = services
  migration.catalog({rules:policyMigration,tools:[...tools,...flows],plugins:pluginsByName})
  runtimeEvents.dispatchEvent(new CustomEvent('catalog',{detail:{tools,flows,plugins,servers:services}}))
  const active = plugins.filter(p => p.enabled)
  manualSkills = active.flatMap(p => p.skills).filter(skill => skill.manual)
  lastQuery = undefined
  const warn = text => h('div','server-error',text)
  const summary = pluginsView.querySelector('summary span')
  const warnings = pluginWarnings.length > 0 || plugins.some(p => p.compatible === false || p.warnings.length)
  summary.textContent = active.length+'/'+plugins.length+' 已启用' + (warnings ? ' · 有提示' : '')
  pluginsView.dataset.warning = String(warnings)
  pluginList.replaceChildren(
    hostDetails(host),
    h('div','', '将插件文件夹放入以下目录后刷新列表。',h('code','',pluginDir)),
    ...(manualSkills.length ? [h('div','', '在输入框键入 / 选择技能，发送时加载正文。')] : []),
    ...pluginWarnings.map(warn),
    ...plugins.toSorted((a,b) => a.bundled-b.bundled).map(p => {
      const blocked = !p.enabled && p.compatible === false
      const action = h('button','',p.enabled ? '停用' : blocked ? '不可启用' : p.bundled ? '启用' : '信任并启用')
      action.dataset.role = p.enabled ? 'plugin-disable' : 'plugin-enable'
      action.dataset.plugin = p.name
      action.ariaLabel = action.textContent+' '+p.name
      action.disabled = blocked
      if (!blocked) action.onclick = () => {
        if(p.enabled&&reviewDisable(p.name))return
        reloadTools('ai.plugin',{name:p.name,stamp:p.stamp,enabled:!p.enabled})
      }
      const meta = [p.bundled && '预装', p.displayName && p.displayName !== p.name && p.name, p.version].filter(Boolean)
      return h('div','plugin-row',
        h('div','plugin-title',h('bdi','',p.displayName || p.name),h('span','',meta.join(' · ')),p.enabled || blocked ? action : null),
        p.description ? h('div','',p.description) : null,
        ...pluginRequirements(p,host),
        h('code','',p.path),
        p.servers.length ? h('div','plugin-policy',h('bdi','', 'MCP 服务　'+p.servers.join('、')),
          h('span','', '默认授权'),policySelect(p)) : null,
        p.skills.length ? h('div','', '技能　',h('bdi','',p.skills.map(s => s.command).join('、'))) : null,
        ...renderPluginViews(p,'plugin.details'),
        ...p.warnings.map(warn),
        p.enabled || blocked ? null : h('div','plugin-title',p.servers.length ? warn('启用后，插件会以当前用户权限运行本地程序。') : null,action))
    }))
  renderSideTools()
  renderSidePlugins(plugins,pluginWarnings,host)
  changed = true
}

function renderSideTools() {
  const groupsByName = new Map()
  sideChecks.clear()
  for (const item of catalog.values()) {
    const label = item.group === 'external' ? pluginsByName.get(item.plugin)?.displayName || item.plugin
      : item.group === 'skill' ? '技能' : groups[item.group] || item.group
    const check = h('input')
    check.type = 'checkbox'
    check.dataset.sideTool = item.name
    sideChecks.set(item.name,check)
    const row = h('label','side-tool',check,h('span','',item.title))
    row.title = [item.description,item.rawName].filter(Boolean).join('\n')
    if (item.blocked) row.append(h('small','','已禁止'))
    if (!groupsByName.has(label)) groupsByName.set(label,[])
    groupsByName.get(label).push(row)
  }
  sideTools.replaceChildren(...Array.from(groupsByName,([name,rows]) => {
    const details = h('details','',h('summary','',icon('down'),h('span','',name),h('small','',rows.length)),...rows)
    details.open = true
    return details
  }),h('p','','没有匹配的工具'))
  filterSideTools()
}

function filterSideTools() {
  if (!sideTools.lastElementChild) return
  const query = sideSearch.value.trim().toLowerCase()
  let total = 0
  for (const group of sideTools.querySelectorAll('details')) {
    const title = group.querySelector('span').textContent
    let count = 0
    for (const row of group.querySelectorAll('label')) {
      row.hidden = ![title,row.textContent,row.title].some(s => s.toLowerCase().includes(query))
      if (!row.hidden) count++
    }
    group.querySelector('small').textContent = count
    group.hidden = !count
    if (query && count) group.open = true
    total += count
  }
  sideTools.lastElementChild.hidden = total > 0
  sideTools.scrollTop = 0
}
sideSearch.oninput = filterSideTools
sideManage.onclick = () => { dismissOverlay(); manage.click() }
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
    const offline = services.some(s=>!s.online)
    const incompatible = p.compatible === false
    const status = h('small','',incompatible ? '不兼容' : !p.enabled ? '已停用' : offline ? '离线' : p.warnings.length ? '有提示' : '已启用')
    status.dataset.status = incompatible ? 'warning' : !p.enabled ? 'off' : offline || p.warnings.length ? 'warning' : 'online'
    const header = h('summary','',icon('down'),h('span','',p.displayName || p.name),status)
    const info = h('div','side-info',h('div','',[p.name,p.version].filter(Boolean).join(' · ')))
    if (p.description) info.append(h('div','',p.description))
    info.append(...pluginRequirements(p,host))
    for (const s of services) info.append(h('div','',s.id+' · '+servicePolicy(s)+' · '+(s.online ? s.count+' 个工具' : s.error || '离线')))
    for (const detail of p.warnings) info.append(h('div','',detail))
    if (p.skills.length) info.append(h('div','',p.skills.map(s=>s.command).join('、')))
    info.append(...renderPluginViews(p,'plugin.sidebar'))
    const group = h('details','',header,info)
    group.dataset.name = p.name
    group.open = opened.has(p.name)
    list.append(group)
  }
}

function skillHints() {
  const query = /^\/\S*$/.test(composer.value) ? composer.value.slice(1).toLowerCase() : null
  if (query === lastQuery) return
  lastQuery = query
  const matches = query === null ? [] : manualSkills.filter(s =>
    s.command.toLowerCase().includes(query) || s.description.toLowerCase().includes(query))
  hints.replaceChildren(...matches.map(({command,description}) => {
    const button = h('button','',h('span','',command),h('span','',description))
    button.dataset.skill = command
    button.title = description
    button.onclick = () => {
      composer.value = command+' '
      composer.focus()
      composer.dispatchEvent(new Event('input'))
    }
    return button
  }))
}

function serverList() {
  const online = servers.filter(s => s.online).length
  const offline = online < servers.length
  serversView.dataset.offline = String(offline)
  serversView.querySelector('summary span').textContent = servers.length ? online + '/' + servers.length + ' 可用' : '暂无服务'
  refresh.querySelector('span').textContent = refresh.disabled ? '正在刷新…' : offline ? '刷新并重连' : '刷新列表'
  find('.server-list').replaceChildren(...servers.map(s => {
    const name = h('bdi','',s.name || s.id)
    const meta = [s.external ? '外部' : '', s.id !== name.textContent ? s.id : '', s.version, servicePolicy(s)].filter(Boolean)
    const row = h('div','server-row',name,h('span','',meta.join(' · ')),h('small','',s.online ? s.count + ' 个工具' : '离线'))
    row.dataset.role = 'tool-server'
    row.dataset.server = s.id
    row.dataset.online = String(s.online)
    if (!s.online && s.error) row.append(h('div','server-error',s.error))
    return row
  }))
}

refresh.onclick = () => reloadTools()
// Settings and the tool menu can submit changes while a save is in progress.
// Apply changes in order, even when a catalog update replaces the controls.
let reloadQueue = Promise.resolve()
function reloadTools(method='ai.refresh',params={}) {
  reloadQueue = reloadQueue.then(() => applyReload(method,params))
  return reloadQueue
}
async function applyReload(method,params) {
  refresh.disabled = sideRefresh.disabled = true
  selection.inert = pluginList.inert = toolList.inert = sideTools.inert = true
  refresh.querySelector('span').textContent = method === 'ai.policy' ? '正在保存…' : '正在刷新…'
  try {
    initTools(await request(method,params))
    toolControls(currentChat,currentBusy)
    if (method !== 'ai.policy' && (!catalog.size || servers.some(s => !s.online))) serversView.open = true
  } catch (error) {
    notify(detail(error))
    return detail(error)
  } finally {
    refresh.disabled = sideRefresh.disabled = false
    selection.inert = pluginList.inert = toolList.inert = sideTools.inert = false
    serverList()
  }
}

export function startTools(chat,from) {
  if (from) {
    const {enabled,names} = options(from)
    preferences.set(chat,{enabled,names:[...names]})
    return
  }
  preferences.set(chat,draft)
  draft = {enabled:false,names:[]}
}

function selectable(name) {
  const item = catalog.get(name)
  return item && !item.blocked
}

export function selectedTools(chat) {
  const {enabled,names} = options(chat)
  return enabled ? names.filter(selectable) : []
}

export function selectedPlugins(names) {
  return new Set(names.map(name=>catalog.get(name)?.plugin).filter(Boolean))
}

function revoke(chat) {
  if (!chat || revocations.get(chat)) return
  const pending = request('ai.revoke',{id:chat.id}).then(() => {
    revocations.delete(chat)
    return true
  }, error => {
    revocations.set(chat,null)
    notify('未能清除本对话的临时授权，发送前将重试。'+detail(error))
    return false
  })
  revocations.set(chat,pending)
}

export function pendingRevocation(chat) {
  if (revocations.get(chat) === null) revoke(chat)
  return revocations.get(chat)
}

export function toolControls(chat,busy) {
  currentChat = chat
  currentBusy = busy
  skillHints()
  const prefs = options(chat)
  // Revocation cancels the current reply. Reconcile selection once it ends.
  // The host still checks each tool definition immediately before execution.
  if (!busy && prefs.names.some(name => !selectable(name))) {
    if (prefs.enabled) revoke(chat)
    prefs.names = prefs.names.filter(selectable)
    if (!prefs.names.length) prefs.enabled = false
  }
  if (busy && menu.matches(':popover-open')) menu.hidePopover()
  toggle.disabled = busy || !catalog.size
  manage.disabled = sideManage.disabled = busy
  const selected = new Set(selectedTools(chat))
  for (const [name,check] of sideChecks) {
    check.checked = selected.has(name)
    check.disabled = busy || !selectable(name)
  }
  // Both selectors update the same chat-scoped choice, including filtered rows.
  const choose = (names,checked) => {
    if (busy || refresh.disabled || !names.length || !names.every(selectable)) return
    Object.assign(prefs,editSelection(selected,names,checked))
    revoke(chat)
    toolControls(chat,false)
  }
  sideTools.onchange = e => choose([e.target.dataset.sideTool],e.target.checked)
  toolList.onchange = e => {
    if (e.target.dataset.tool && e.target.type === 'checkbox') choose([e.target.dataset.tool],e.target.checked)
  }
  toggle.ariaPressed = String(prefs.enabled)
  toggle.replaceChildren(icon('tools'),prefs.enabled ? '工具 · '+prefs.names.length : '工具')
  toggle.title = busy ? '生成结束后可以更改工具' : prefs.enabled ?
    '已开启 ' + prefs.names.length + ' 个工具，点击关闭并清除本对话的临时授权' :
    prefs.names.length ? '重新开启上次选择的 '+prefs.names.length+' 个工具' : '为本次对话选择工具'
  toggle.parentElement.classList.toggle('enabled',prefs.enabled)
  toggle.onclick = () => {
    const next = toggleSelection(prefs)
    if (!next) return manage.click()
    Object.assign(prefs,next)
    if (!prefs.enabled) revoke(chat)
    toolControls(chat,false)
    composer.focus()
  }
  const renderMenu = () => {
    changed = false
    serverList()
    const source = sourcePicker.value
    const chatTools = source === 'chat'
    selection.hidden = !chatTools
    find('.policy-help').textContent = help[source]
    find('.policy-note').textContent = source === 'global' ? '全局禁用不会移除各来源保存的策略。' :
      '「自动判断」沿用预装工具默认规则，外部工具须声明本地只读才会自动运行。「仅写入询问」会免确认读取。'+
      (chatTools ? '关闭工具或调整勾选会清除本次对话的临时授权。' : '')
    for (const select of pluginList.querySelectorAll('[data-role=plugin-policy]')) {
      if (select.dataset.source === source) continue
      select.replaceWith(policySelect(pluginsByName.get(select.dataset.plugin)))
    }
    const sections = new Map()
    const items = chatTools ? catalog.values() : [...catalog.values(),...macroOnly,...macroFlows]
    for (const item of items) {
      if (!chatTools && item.group === 'skill') continue
      if (source === 'view' && (item.group !== 'external' || item.macro?.macroOnly || item.flow)) continue
      if ((source === 'macro' || source === 'recording') && item.group === 'conversation') continue
      const key = groups[item.group] ? item.group : 'other'
      if (!sections.has(key)) {
        const heading = h('h3','',groups[key] || '其他动作')
        if (chatTools && presets.has(key)) {
          const button = h('button')
          button.dataset.toolGroup = key
          heading.append(button)
        }
        sections.set(key,h('section','',heading))
      }
      const name = h('span','tool-name',h('bdi','',item.title))
      if (item.group === 'external') {
        const hint = item.readOnly ? item.localOnly ? ' · 声明本地只读' : ' · 声明只读' : ''
        name.append(h('code','',item.server+' / '+item.rawName+hint))
      }
      const plugin = pluginsByName.get(item.plugin)
      if (plugin?.globalDeny || item.globalDeny) name.append(h('small','',plugin?.globalDeny ? '插件全局禁用' : '工具全局禁用'))
      const label = chatTools ? h('label','',name) : h('div','policy-name',name)
      if (chatTools) {
        const check = h('input')
        check.type = 'checkbox'
        check.disabled = !!item.blocked
        check.dataset.tool = item.name
        label.prepend(check)
      }
      label.title = item.description
      const policy = item.group === 'skill' ? h('small','', '无需确认') : policySelect(plugin,item)
      sections.get(key).append(h('div','tool-row',label,policy))
    }
    const column = (...keys) => h('div','',...keys.map(key => sections.get(key)))
    const builtins = [column('basic','terminal','files','data','http'),column('conversation','desktop','input','uia','vision','ocr')]
    const rows = builtins.filter(el => el.childElementCount)
    for (const key of ['skill','external','other']) {
      const section = sections.get(key)
      if (!section) continue
      section.className = 'external-tools'
      rows.push(section)
    }
    if (!rows.length) rows.push(h('p','','此范围暂无可设置的工具。'))
    toolList.replaceChildren(...rows)
  }
  const syncMenu = () => {
    role('tool-count').textContent = selected.size ? '本次对话已选 '+selected.size+' 项' : '按需勾选工具或分组'
    selectAll.textContent = '全选预装 ('+bundled.length+')'
    selectAll.disabled = bundled.every(name => selected.has(name))
    selectAll.onclick = () => choose(bundled,true)
    clear.disabled = !selected.size
    clear.onclick = () => choose([...selected],false)
    for (const check of toolList.querySelectorAll('input[data-tool]')) check.checked = selected.has(check.dataset.tool)
    for (const button of toolList.querySelectorAll('button[data-tool-group]')) {
      const group = button.dataset.toolGroup, names = presets.get(group)
      const count = names.filter(name => selected.has(name)).length
      const all = count === names.length
      const action = all ? '取消全选' : '全选'
      button.textContent = action+' '+count+'/'+names.length
      button.ariaLabel = action+'「'+groups[group]+'」组，已选 '+count+' 项，共 '+names.length+' 项'
      button.onclick = () => choose(names,!all)
    }
  }
  if (menu.matches(':popover-open')) {
    if (changed) renderMenu()
    syncMenu()
  }
  sourcePicker.onchange = () => {
    renderMenu()
    syncMenu()
    menu.scrollTop = 0
  }
  manage.onclick = () => {
    sourcePicker.value = 'chat'
    renderMenu()
    syncMenu()
    if (!catalog.size || servers.some(s => !s.online)) serversView.open = true
    const anchor = toggle.getBoundingClientRect()
    menu.style.left = Math.max(6,Math.min(anchor.left,window.innerWidth-520))+'px'
    menu.style.bottom = (window.innerHeight-anchor.top+9)+'px'
    menu.style.maxHeight = Math.max(120,anchor.top-18)+'px'
    menu.showPopover()
    menu.scrollTop = 0
  }
}

// History can reference a disconnected server that no longer appears in the catalog.
function externalTool(name) {
  const item = catalog.get(name)
  if (item?.group === 'external') return item
  const separator = name.indexOf('__')
  if (!item && separator > 0) return {server:name.slice(0,separator),rawName:name.slice(separator+2)}
}

export function updateStep(job,step,ticket,{rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,receipt,question,sessionPreview}) {
  if (sessionPreview) job.sessionPreview = sessionPreview
  const reply = job.reply
  reply.steps ??= []
  // Only the final response goes into later turns. A model may stream an
  // interim introduction before it decides to request a tool.
  if (step.round !== job.round) {
    job.round = step.round
    reply.content = ''
  }
  reply.steps[step.seq-1] = step
  const external = externalTool(step.name)
  if (receipt && !external) {
    receipts.set(step,receipt)
    if (receipt.image || receipt.steps || receipt.lines || step.name==='read_clipboard') expanded.add(step)
    if (receipt.steps) {
      for (const previous of reply.steps) if (previous !== step && previous.name === 'update_plan') expanded.delete(previous)
    }
  }
  if (ticket) job.approval = {seq:step.seq,ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,question,external}
  else if (job.approval?.seq === step.seq) job.approval = null
}

export function interruptSteps(message) {
  for (const step of message.steps ?? []) {
    if (['queued','running','approval'].includes(step.state)) step.state = 'stopped'
  }
}

function approvalView(step,job) {
  const card = h('div','permission')
  const actions = h('div','permit-actions')
  const {ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,question,external} = job.approval
  const group = external && chatPlugin ? h('input') : null
  const buttons = []
  if (question) {
    actions.classList.add('question-options')
    question.options.forEach((text,i) => buttons.push(['choice-'+i,text,'choice-'+i]))
    buttons.push(['deny-tool','跳过问题','deny'])
  } else {
    buttons.push(['deny-tool','拒绝','deny'])
    if (rememberable || canSave || group) buttons.push(['allow-chat','本次对话允许','chat'])
    if (canSave) buttons.push(['allow-always','始终允许此工具用于对话','always'])
    if (sendPreview) buttons.push(['allow-local','仅在本机预览','local'])
    buttons.push(['allow-once',sendPreview ?? '允许一次','once'])
  }
  for (const [key,label,decision] of buttons) {
    const btn = h('button',decision === 'once' ? 'primary' : '',label)
    btn.dataset.role = key
    btn.onclick = async () => {
      if (job.approval?.ticket !== ticket || btn.hidden) return
      const choice = decision === 'chat' && group?.checked ? 'chat-plugin' : decision
      for (const button of actions.children) button.disabled = true
      if (group) group.disabled = true
      try {
        await request('ai.decide',{id:job.id,ticket,decision:choice})
      } catch (error) {
        if (job.approval?.ticket !== ticket) return
        notify(detail(error))
        for (const button of actions.children) button.disabled = false
        if (group) group.disabled = false
      }
    }
    actions.append(btn)
  }
  if (question) {
    card.append(h('strong','',question.question),
      h('p','', '你的选择会发送至 ',h('bdi','',job.base),'。后续操作仍需单独确认。'),actions)
    return card
  }
  if (external) {
    const code = h('pre','tool-preview')
    code.textContent = typeof preview === 'string' ? preview : JSON.stringify(preview,null,2)
    card.append(
      h('strong','',icon('lock'),'允许调用外部工具吗？'),
      h('code','path','插件　',h('bdi','',external.plugin),'\n服务　',h('bdi','',external.server),'\n工具　',h('bdi','',external.rawName)),
      h('p','', '以下参数将交给本地服务 ',h('bdi','',external.server),' 执行。执行结果将发送至模型服务 ',h('bdi','',job.base),'。'),
      code,
    )
  } else {
    card.append(
      h('strong','',icon('lock'),'允许'+(catalog.get(step.name)?.title ?? step.name)+'吗？'),
      h('code','path',step.input),
    )
    if (preview) card.append(h('pre','tool-preview',preview))
    card.append(
      h('p','',(impact[step.name] ?? '将执行此工具并发送结果')+'。'),
      h('p','', '模型服务　',h('bdi','',job.base)),
    )
  }
  if (rememberable) card.append(h('p','', '「本次对话允许」仅限此工具访问当前路径，重启后失效。'))
  if (canSave) {
    const files = catalog.get(step.name)?.group === 'files'
    const scope = files ? '所有路径和参数' : '所有参数'
    card.append(h('p','',(rememberable ? '' : '「本次对话允许」适用于此工具的'+scope+'。')+
      '始终允许后，所有对话都可用任意参数调用此工具'+(files ? '，访问任意路径' : '')+'。宏、录制和插件视图仍需单独授权。'))
  }
  if (group) {
    group.type = 'checkbox'
    group.dataset.role = 'approval-group'
    const always = actions.querySelector('[data-role=allow-always]')
    const list = h('pre','tool-preview',groupTools.join('\n'))
    list.hidden = true
    const scope = card.lastElementChild
    group.onchange = () => {
      if (always) always.hidden = group.checked
      scope.hidden = group.checked
      list.hidden = !group.checked
      // Keep the approval buttons above the composer as the list expands.
      actions.scrollIntoView({block:'nearest'})
    }
    card.append(h('label','approval-group',group,'本次对话一并允许该插件的 '+groupTools.length+' 个已选工具（所有参数）'),list)
  }
  card.append(actions)
  return card
}

function showReceipt(info,value) {
  if (!value) return
  if (value.image?.startsWith('data:image/png;base64,')) {
    const image = h('img','window-shot')
    image.alt = '工具返回的图片'
    image.src = value.image
    info.append(image)
  }
  if (value.choice) info.append(h('div','',value.question),h('div','', '已选择　',value.choice))
  for (const item of value.steps ?? []) {
    const mark = {pending:'○',in_progress:'◉',completed:'✓'}[item.status]
    info.append(h('div','plan-item '+item.status,h('span','',mark),item.text))
  }
  for (const text of [value.stdout,value.stderr]) {
    if (text) info.append(h('pre','tool-preview',text))
  }
  for (const p of value.processes??[]) info.append(h('code','',p.name+' · '+(p.process_id??p.pid)))
  if (typeof value.text === 'string') info.append(h('pre','tool-preview',value.text || (value.lines?'没有识别出文字':'没有文本')))
  for (const lang of value.languages ?? []) {
    info.append(h('div','',lang.name,' · ',lang.tag,lang.tag===value.default_language?' · 默认':''))
  }
  const position = (match) => {
    const score = typeof match.score==='number' ? ' · '+(match.score*100).toFixed(1)+'%' : ''
    return (match.text ? match.text+'　' : '') + '中心 ('+match.center_x+', '+match.center_y+')'+score
  }
  for (const target of value.targets ?? []) {
    info.append(h('div','', (target.type?'目标 ':'模板 ')+(target.index+1)+'　',target.found ? target.matches.map(position).join('、') : '未命中'))
  }
  for (const match of value.matches ?? []) {
    info.append(h('code','',match.path ? match.path+(match.line ? ' · 第 '+match.line+' 行' : '') : position(match)))
    if (match.snippet) info.append(h('pre','tool-preview',match.snippet))
  }
  for (const item of value.windows ?? []) {
    info.append(h('div','',item.title,' · ',item.width+' × '+item.height))
  }
  const controls = value.controls ?? (value.found && value.control_type ? [value] : [])
  if (controls.length) info.append(h('pre','tool-preview',controls.map(item => {
    const parent = [item.parent_name,item.parent_id].filter(Boolean).join(' / ')
    const row = [item.control_type,item.name,item.automation_id && 'ID '+item.automation_id,
      parent && '父控件 '+parent,item.enabled === false && '已禁用',item.offscreen && '屏幕外',
      item.can_invoke && '可调用',item.can_set_value && '可填写',
      item.checked === true && '已勾选',item.checked === false && '未勾选',
      item.selected === true && '已选中',item.selected === false && '未选中']
    return '  '.repeat(item.depth ?? 0)+row.filter(Boolean).join(' · ')
  }).join('\n')))
}

export function toolTrace(message,job) {
  if (!message.steps?.length) return null
  const trace = h('div','tool-trace')
  for (const step of message.steps) {
    const {name,input,output,state} = step
    const el = h('div','tool-step')
    el.dataset.role = 'tool-call'
    el.dataset.state = state
    if (state === 'approval' && job?.approval?.seq === step.seq && job.reply === message) {
      el.append(approvalView(step,job))
    } else {
      const external = externalTool(name)
      const title = external?.rawName || catalog.get(name)?.title || name
      const short = external ? external.server : input.startsWith('「') ? input.split('」 · ')[0].replace(/^「/,'') :
        name === 'calculate' ? input : input.split(/[\\/]/).at(-1)
      const glyph = {success:'check',denied:'lock',error:'close',stopped:'stop'}[state] ?? 'reload'
      const summary = h('summary','',icon(glyph),h('span','step-name',title),
        h('span','step-subject',short),h('span','step-result',!external && state === 'success' ? output : labels[state]),icon('down'))
      const receipt = receipts.get(step)
      const info = h('div','step-info')
      if (!receipt?.steps && !receipt?.image) info.append(h('div','',`第 ${step.round} 轮 · ${name} · ${labels[state]}`))
      if (!external) {
        if (input && !receipt?.image) info.append(h('code','',input))
        if (output && !receipt?.steps && !receipt?.image) info.append(h('div','',output))
        showReceipt(info,receipt)
      }
      const details = h('details','',summary,info)
      details.open = expanded.has(step)
      details.ontoggle = () => details.open ? expanded.add(step) : expanded.delete(step)
      el.append(details)
      // Only host-produced error summaries are stored here. Tool results,
      // argument previews and the external service's raw error stay hidden.
      if (external && state === 'error' && output) el.append(h('div','step-hint',output))
    }
    trace.append(el)
  }
  if (job?.reply === message && job.sessionPreview) trace.append(sessionButton(job))
  return trace
}
