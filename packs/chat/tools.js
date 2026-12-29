import {h,icon} from '../../sdk/core.js'
import {find,role,notify,detail,dismissOverlay,scoped,policyItems,servers,pluginsByName,policySelect,serverList,policyHelp as help} from '../../sdk/workspace.js'
import {request,runtimeEvents} from './bridge.js'
import {editSelection,presetGroups,toggleSelection} from './tool-selection.js'
export const catalog=new Map()
let presets = new Map(), bundled = [], manualSkills=[], interactiveSource
const preferences = new WeakMap()
// A failed revoke must survive switching chats and toggling tools back on.
// Each chat has at most one outstanding revoke, or null to retry on send.
const revocations = new WeakMap()
const groups = {basic:'基础', data:'数据处理', files:'文件', http:'网络请求', terminal:'终端', desktop:'窗口与取色', input:'键鼠输入', vision:'图像识别', ocr:'文字识别 · OCR', uia:'控件树', conversation:'任务协作', skill:'技能 · 模型可按需读取正文，工具需单独授权', external:'外部工具 · 手动选择'}
const menu = find('#tool-menu')
const refresh = role('tool-refresh'), serversView = role('tool-servers')
const pluginsView = role('plugins'), pluginList = find('.plugin-list')
const toolList = find('.tool-list')
const selection = find('.tool-selection'), selectAll = role('tool-select-all'), clear = role('tool-clear')
const sourcePicker = role('policy-source')
const sideChecks = new Map()
let toggle,manage,sideTools,sideSearch,sideManage,composer,hints
export function attachToolPicker(){
  toggle=role('tool-toggle')
  manage=role('tool-manage')
  sideTools=find('#chat-tool-list')
  sideSearch=role('chat-tool-search')
  sideManage=role('side-tool-manage')
  composer=role('composer')
  hints=role('skill-hints')
  sideSearch.oninput=filterSideTools
  sideManage.onclick=()=>{dismissOverlay();manage.click()}
  role('tool-done').onclick=()=>{menu.hidePopover();composer.focus()}
  runtimeEvents.addEventListener('catalog',({detail:{tools,plugins,policyDomains}})=>{
    interactiveSource=policyDomains?.find(d=>d.service==='ai'&&d.set==='interactive')?.id
    catalog.clear()
    for(const item of tools){
      if(item.group==='skill')catalog.set(item.name,item)
      else if(interactiveSource&&item.policyScopes?.includes(interactiveSource))catalog.set(item.name,scoped(item,interactiveSource))
    }
    manualSkills=plugins.filter(p=>p.enabled).flatMap(p=>p.skills??[]).filter(s=>s.manual)
    if(manualSkills.length)pluginList.prepend(h('div','','在输入框键入 / 选择技能，发送时加载正文。'))
    for(const row of pluginList.querySelectorAll('.plugin-row')){
      const skills=pluginsByName.get(row.querySelector('[data-plugin]')?.dataset.plugin)?.skills
      if(skills?.length)row.append(h('div','','技能　',h('bdi','',skills.map(s=>s.command).join('、'))))
    }
    for(const row of find('#side-plugin-list').querySelectorAll('details[data-name]')){
      const skills=pluginsByName.get(row.dataset.name)?.skills
      if(skills?.length)row.querySelector('.side-info').append(h('div','',skills.map(s=>s.command).join('、')))
    }
    presets=presetGroups(catalog.values(),interactiveSource)
    bundled=[...presets.values()].flat()
    lastQuery=undefined
    changed=true
    renderSideTools()
  })
  return ()=>{
    if(menu.matches(':popover-open'))menu.hidePopover()
    toggle=manage=sideTools=sideSearch=sideManage=composer=hints=undefined
    role('tool-done').onclick=null
    sideChecks.clear()
    draft={enabled:false,names:[]}
    toolList.replaceChildren()
    toolList.onchange=sourcePicker.onchange=selectAll.onclick=clear.onclick=null
  }
}
let lastQuery,changed=true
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

function renderSideTools() {
  if(!sideTools)return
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
  if(!composer)return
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
    const chatTools = source === interactiveSource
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
    const items = chatTools ? catalog.values() : policyItems(source)
    for (const item of items) {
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
    sourcePicker.value = interactiveSource ?? 'global'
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
