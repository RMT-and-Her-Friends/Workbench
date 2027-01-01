import {defaultEditor,previewDefaults} from './action-defaults.js'
import {walkSteps} from './step-links.js'
import {macroToolSteps} from './tool-dependencies.js'
import {h,icon} from '../../sdk/core.js'
import {bindingIssue,offerDefinition,savedDefinition} from './tool-definition.js'
import {detail,tool} from '../../sdk/workspace.js'
import {macroPolicies} from './tool-policies.js'
import {request,runtimeEvents,features} from './bridge.js'
import {fields, validateArgs} from './fields.js'
import {actionFields, actionIssue} from './action.js'
import {button, canProbe, toolNode} from './steps.js'
import {calendarIssue, calendarPreview, intervalIssue, localStamp, parseStamp, nextInterval, repeats, setRepeat, weekdays} from './calendar.js'
import {keys,modifiers,hotkeyModes,legacyPeers} from './hotkeys.js'
import {windowFields,windowIssue} from './window.js'

const types = {
  hotkey: ['快捷键','keyboard'],
  startup: ['启动时','play'],
  interval: ['间隔','clock'],
  daily: ['定时','clock'],
  poll: ['条件监测','scan'],
  event: ['插件事件','layers'],
}

function input(name,type,value,change) {
  const el = h('input')
  el.type = type
  el.dataset.role = 'trigger-'+name
  if (type === 'checkbox') el.checked = value
  else el.value = value
  el.oninput = () => change(type === 'checkbox' ? el.checked : type === 'number' ? el.valueAsNumber : el.value)
  return el
}

function select(name,label,options,value,change) {
  const el = h('select')
  el.ariaLabel = label
  el.dataset.role = 'trigger-'+name
  for (const [id,text] of options) el.add(new Option(text,id))
  el.value = value
  el.oninput = () => change(el.value)
  return el
}

function hotkey(t,pickers) {
  const line = h('div','mt-line')
  const parts = t.key.split('+')
  const hint = h('small','','单键会全局占用，暂停后仍保留在用的停止键。')
  const options = h('div','mt-line'), scope=h('div','mt-scope')
  const update = () => {
    t.key = modifiers.filter((_,i) => checks[i].checked).concat(key.value).join('+')
    hint.hidden = t.key !== key.value || t.window!==undefined
  }
  const checks = modifiers.map(name => input(name.toLowerCase(),'checkbox',parts.includes(name),update))
  const key = select('key','主键',keys.map(k => [k,k]),parts.at(-1),update)
  checks.forEach((check,i) => line.append(h('label','',check,modifiers[i])))
  const mode=select('mode','触发方式',hotkeyModes,t.mode??'press',value=>{
    t.mode=value
    delete t.thresholdMs
    showMode()
  })
  function showMode(){
    options.replaceChildren()
    if(t.mode==='longPress'||t.mode==='doublePress'){
      const long=t.mode==='longPress'
      const ms=input('threshold','number',t.thresholdMs??(long?500:300),v=>t.thresholdMs=v)
      ms.min=50
      ms.max=10000
      options.append(h('label','',long?'持续按住':'两次按下间隔不超过',ms,'毫秒'))
    }
    if(t.mode==='toggle')options.append(h('small','','再按一次，停止由此规则启动的运行。'))
    if(t.mode==='hold')options.append(h('small','','按下启动，松开任一组合键即停止本次运行。'))
    options.hidden=!options.childElementCount
  }
  const filter=input('scoped','checkbox',t.window!==undefined,on=>{
    if(on)t.window={}
    else delete t.window
    showScope()
  })
  function showScope(){
    hint.hidden=filter.checked||t.key!==key.value
    scope.replaceChildren()
    if(filter.checked)scope.append(
      windowFields(t.window,value=>t.window=value??{},{role:'trigger-window',
        pick:pickers.pickWindow&&((options)=>pickers.pickWindow({...options,scope:true}))}),
      h('small','','仅在匹配的前台窗口生效。同键规则分别判断，按列表顺序分配本宏名额。'))
    scope.hidden=!filter.checked
  }
  showScope()
  showMode()
  line.append('+',key,mode,hint)
  return h('div','mt-calendar',line,options,h('label','mt-line',filter,'限定前台窗口'),scope)
}

function interval(t){
  const seconds=input('seconds','number',t.seconds,v=>t.seconds=v)
  seconds.min=1
  seconds.max=86400
  const dates=h('div','mt-dates'), preview=h('div','mt-preview')
  const anchor=input('anchored','checkbox',t.startAt!==undefined,on=>{
    if(on)t.startAt=Math.ceil((Date.now()+1000)/60000)*60000
    else {delete t.startAt;delete t.endAt}
    render()
  })
  function stamp(name,field,label){
    const el=input(name,'datetime-local',localStamp(t[field]),value=>{
      if(!value&&!el.validity.badInput&&field==='endAt')delete t.endAt
      else t[field]=parseStamp(value)
    })
    el.step=1
    el.min='1970-01-01T00:00:00'
    el.max='9999-12-31T23:59:59'
    return h('label','',label,el)
  }
  function render(){
    dates.replaceChildren()
    dates.hidden=!anchor.checked
    if(anchor.checked)dates.append(h('div','mt-line',stamp('start-at','startAt','起点'),stamp('end-at','endAt','截止（可选）')))
  }
  function refresh(){
    const next=nextInterval(t)
    const plan=next!==undefined?'下次计划 · '+new Date(next).toLocaleString():'当前范围内没有后续计划。'
    preview.textContent=!t.enabled?'已停用':intervalIssue(t)||(anchor.checked?plan:'启用或恢复后等待一个间隔再启动。')
  }
  render()
  refresh()
  return {body:h('div','mt-calendar',h('div','mt-line',h('label','','每隔',seconds,'秒启动一次'),
    h('label','',anchor,'固定周期起点')),dates,preview),refresh}
}

function timeLimit(target,root=false){
  const el=input(root?'macro-limit':'limit','number',target.maxRunSeconds??'',v=>{
    if(el.value===''&&!el.validity.badInput)delete target.maxRunSeconds
    else target.maxRunSeconds=v
  })
  el.min=0
  el.max=604800
  el.placeholder=root?'不限':'跟随宏'
  return h('label','mt-line mt-limit',root?'宏最长运行':'本次最长运行',el,'秒',
    h('small','',root?'含暂停和等待授权，0 表示不限。':'留空跟随宏，0 表示不限。'))
}

function limitIssue(target){
  const n=target.maxRunSeconds
  if(n!==undefined&&(!Number.isInteger(n)||n<0||n>604800))return '最长运行时间应为 0 至 604800 之间的整数秒数。'
}

function calendar(t) {
  const body = h('div','mt-calendar')
  const preview = h('div','mt-preview')
  const details = h('div','mt-dates')
  const mode = select('repeat','重复方式',repeats,t.repeat ?? 'daily',value => {
    setRepeat(t,value)
    render()
  })
  const time = input('time','time',t.time,v => t.time = v)
  function date(name,label,key) {
    const control = input(name,'date',t[key] ?? '',value => {
      if (t.kind === 'daily') setRepeat(t,'daily')
      if (value || control.validity.badInput) t[key] = value
      else delete t[key]
    })
    control.min = '0001-01-01'
    control.max = '9999-12-31'
    return h('label','',label,control)
  }
  function render() {
    details.replaceChildren()
    if (t.repeat === 'once') {
      details.append(h('div','mt-line',date('date','启动日期','date')))
      return
    }
    if (t.repeat === 'weekly') {
      const choices = weekdays.map((name,i) => {
        const check = input('weekday','checkbox',t.weekdays.includes(i+1),checked => {
          t.weekdays = checked ? [...t.weekdays,i+1].sort() : t.weekdays.filter(n => n !== i+1)
        })
        check.value = i+1
        return h('label','',check,name)
      })
      details.append(h('div','mt-line',...choices))
    }
    if (t.repeat === 'monthly') {
      const days = Array.from({length:31},(_,i) => [i+1,(i+1)+' 日'])
      days.push(['last','最后一天'])
      const day = select('day','每月日期',days,t.day,v => t.day = v === 'last' ? v : Number(v))
      details.append(h('div','mt-line',h('label','','每月',day),'当月没有该日时跳过。'))
    }
    details.append(h('div','mt-line',date('start-date','开始','startDate'),date('end-date','结束','endDate'),
      h('small','','可留空，含首尾两天')))
  }
  render()
  body.append(h('div','mt-line',mode,h('label','','本机时间',time)),details,preview,
    h('small','','启动、启用或恢复时已到的时刻和错过的计划均不补跑。'))
  let revision = 0
  const refresh = async () => {
    const current = ++revision
    preview.textContent = t.enabled ? calendarIssue(t) : '已停用'
    if (preview.textContent) return
    if(!features.calendar){
      preview.textContent='当前宏服务不支持预览，请核对已有计划。'
      return
    }
    try {
      const result = await request('macro.calendar',t)
      if (current === revision) preview.textContent = calendarPreview(result)
    } catch (e) { if (current === revision) preview.textContent = detail(e) }
  }
  refresh()
  return {body,refresh}
}

function eventSource(s) {
  return s.macro?.trigger?.mode==='event' && s.macro.macro===true &&
    s.readOnly && s.localOnly && s.confirm!=='question' && !s.flow &&
    s.parameters?.properties?.cursor?.type==='string'
}

// The plugin receives the cursor from the scheduler. Never save it in the
// user's arguments, including when the plugin advertises a default.
function eventFields(s) {
  const {cursor,...properties}=s.parameters.properties
  const required=Array.isArray(s.parameters.required)?s.parameters.required.filter(k=>k!=='cursor'):[]
  return {...s,parameters:{...s.parameters,properties,required}}
}

function hasVariable(value) {
  return value && typeof value === 'object' && (Object.hasOwn(value,'$var') || Object.values(value).some(hasVariable))
}

// Review a snapshot while the original trigger editor remains open and inert.
export async function reviewArchive(params,issue,maxRunSeconds){
  let review,headlessAvailable=false
  async function prepare(options){
    const result=await request('macro.prepareAutomation',options)
    if(!result.review?.ticket||!result.review.summary?.length||
      (options.headless&&result.headlessAvailable!==true))throw Error('没有收到完整的授权范围，请重新核对。')
    return result
  }
  if(!issue&&!features.automation)issue='当前宏服务不支持定时归档授权，请更新宏服务。'
  if(!issue){
    try{
      const result=await prepare(params)
      review=result.review
      headlessAvailable=result.headlessAvailable===true
    }catch(error){issue=detail(error)}
  }
  const summary=h('div','mt-summary',review?review.summary.join('\n'):issue)
  summary.dataset.role='automation-summary'
  if(!review)summary.role='alert'
  const cancel=button('automation-cancel','取消',()=>dialog.close())
  const manual=button('automation-manual','仅手动运行',()=>dialog.close('manual'))
  const allow=button('automation-allow','允许自动执行',()=>dialog.close('allow'))
  allow.className='primary'
  allow.disabled=!review
  let option
  if(headlessAvailable){
    let revision=0
    const check=h('input')
    check.type='checkbox'
    check.dataset.role='automation-headless'
    option=h('label','',check,'允许本机脚本通过无界面命令随时按以上范围启动归档')
    check.oninput=async()=>{
      // A change invalidates the previous ticket, even if the user switches back.
      const current=++revision
      review=null
      allow.disabled=true
      summary.role='status'
      summary.textContent='正在重新核对授权范围…'
      try{
        const result=await prepare(check.checked
          ?{...params,headless:true,maxRunSeconds:maxRunSeconds??null}
          :{...params,headless:false})
        if(current!==revision||!dialog.open)return
        summary.textContent=result.review.summary.join('\n')
        review=result.review
        allow.disabled=false
      }catch(error){
        if(current!==revision||!dialog.open)return
        summary.role='alert'
        summary.textContent=detail(error)
      }
    }
  }
  const dialog=h('dialog','ma-dialog',
    h('h2','',review?'核对自动归档范围':'暂时无法自动归档'),
    h('p','','选择「仅手动运行」会保存设置，并停用此宏的全部触发器。'),
    summary,option,h('footer','',cancel,manual,allow))
  dialog.id='macro-automation'
  dialog.ariaLabel='自动归档授权'
  dialog.onkeydown=event=>event.stopPropagation()
  document.body.append(dialog)
  const closed=new Promise(resolve=>dialog.onclose=resolve)
  dialog.showModal()
  cancel.focus()
  await closed
  dialog.remove()
  if(dialog.returnValue==='manual')return {triggers:params.triggers.map(rule=>({...rule,enabled:false}))}
  if(dialog.returnValue==='allow'&&review)return {triggers:params.triggers,ticket:review.ticket}
}

// The window picker opens a second modal. Neither dialog edits the saved item.
export function editTriggers({item,library,uuid,tools,pickers,errors,automation,revision,save}) {
  const draft = structuredClone(item.triggers ?? [])
  const archive=!!automation||macroToolSteps(item.steps,library.items).some(n=>
    n.plugin==='rmt-files'&&n.server==='files'&&n.rawName==='archive_files')
  const limits={maxRunSeconds:item.maxRunSeconds}
  const limit=h('div','',timeLimit(limits,true))
  const instances=input('instances','number',item.maxInstances??'',()=>{})
  instances.min=1
  instances.max=32
  instances.placeholder='继承'
  limit.append(h('label','','同宏并发上限（1～32，留空继承）',instances))
  const reviews=new Map()
  function preview() {
    const items=library.items.map(m=>m===item?{...m,triggers:draft}:m)
    for(const [rule,box] of reviews){
      const peers=legacyPeers(rule,items)
      box.hidden=!peers.length
      box.replaceChildren()
      if(!peers.length)continue
      const check=input('review-overlap','checkbox',false,()=>{})
      box.append(h('label','',check,'确认本条旧规则在以下窗口条件同时命中时也可启动（保存后生效）'),
        ...peers.map(peer=>h('p','',peer)))
    }
  }
  const sources = {poll:tools.filter(canProbe),event:tools.filter(eventSource).map(eventFields)}
  const lookup = ({node:n,kind}) => sources[kind].find(s => s.plugin === n?.plugin && s.server === n.server && s.rawName === n.rawName)
  const node = s => toolNode(s,uuid())
  const dialog = h('dialog'), list = h('div','mt-list'), add = h('div','mt-add')
  dialog.id = 'macro-triggers'
  dialog.dataset.triggerOwner = item.id
  dialog.ariaLabel = '触发器'
  const close = () => dialog.close()
  const heading = h('div','dialog-title',h('h2','','触发器'),h('span','',item.name),tool('close','关闭',close))
  const message = h('p','mt-error')
  message.role = 'alert'
  const submit = button('trigger-save','保存',commit)
  submit.className = 'primary'
  const footer = h('footer','',button('trigger-cancel','取消',close),submit)
  const policyRows = h('div','mt-policies')
  const policies = h('details','mt-permissions',h('summary','','涉及的工具和子宏'),
    h('p','',archive?'启用触发器前需确认归档范围。未信任的宏或子宏不会自动运行。':
      '自建宏保存后生效。未信任的宏或子宏不会自动运行。'),policyRows)
  function refreshPolicies() {
    const probes = draft.filter(t=>sources[t.kind] && t.enabled).map(t=>t.node)
    const rows = macroPolicies([...probes,...item.steps],library.items)
    policyRows.replaceChildren(...rows)
    policies.hidden = !rows.length
  }
  const refresh = () => queueMicrotask(refreshPolicies)
  runtimeEvents.addEventListener('catalog',refresh)
  dialog.append(heading,h('p','','编辑期间跳过此宏的自动触发，其他宏仍按原规则运行。'),limit,add,list,
    policies,h('div','mt-approval'),message,footer)

  // Keep the approval buttons accessible while a picker is pending.
  const pickerOptions = {...pickers,noBindings:true}
  for (const key of ['pickWindow','pickControl','pickFile']) if (pickers[key]) pickerOptions[key] = async (...args) => {
    const controls = [heading,limit,add,list,policies,footer]
    for (const el of controls) el.inert = true
    try { return await pickers[key](...args) }
    finally { for (const el of controls) el.inert = false }
  }

  function monitor(t,changed) {
    const body = h('div','mt-monitor')
    const event = t.kind==='event'
    const monitors = sources[t.kind]
    const spec = lookup(t)
    const label = event?'事件来源':'检测动作'
    const options = monitors.map(s => [s.name,(s.title || s.rawName)+(event?' · '+s.plugin:'')])
    if (!spec) options.unshift(['',(t.node?.title || label)+'（不可用）'])
    const choice = select('tool',label,options,spec?.name ?? '',name => {
      if (!name) return
      const next = monitors.find(s => s.name === name)
      t.node = node(next)
      applyDefaults(t,next)
      refreshPolicies()
      changed()
      body.replaceWith(monitor(t,changed))
    })
    if (!spec) choice.options[0].disabled = true
    const edge = event?null:select('edge','触发条件',[['rising','出现时'],['falling','消失时']],t.edge,v => t.edge = v)
    const interval = input('interval-ms','number',t.intervalMs,v => t.intervalMs = v)
    interval.min = 500
    interval.max = 60000
    body.append(h('div','mt-line',choice,edge,h('label','','每隔',interval,'毫秒检测一次')))
    if (spec) {
      if (offerDefinition(t.node,spec)) {
        body.append(button('trigger-adopt','核对参数后采用新定义',() => {
          t.node.definition = savedDefinition(spec)
          changed()
          body.replaceWith(monitor(t,changed))
        }))
      }
      body.append(fields(t.node,spec,changed,pickerOptions))
    }
    body.append(h('p','',event
      ?'首次连接、重连或恢复时跳过已有事件。保存时一并核对事件来源。'
      :'首次检测只记录状态。保存时一并核对检测动作和窗口权限。'))
    return body
  }

  function row(t) {
    const [title,glyph] = types[t.kind === 'schedule' ? 'daily' : t.kind]
    const error = h('p','mt-error',t.enabled && (errors?.[t.id] || actionIssue(item.action,t.args,false,t.linkedPresetId)) || '')
    error.role = 'alert'
    const changed = () => { error.textContent = '' }
    const enabled = input('enabled','checkbox',t.enabled,v => t.enabled = v)
    const remove = tool('trash','删除'+title,() => {
      draft.splice(draft.indexOf(t),1)
      card.remove()
      reviews.delete(t)
      preview()
      refreshPolicies()
    })
    remove.dataset.role = 'trigger-delete'
    function move(delta){
      const i=draft.indexOf(t),j=i+delta
      if(j<0||j>=draft.length)return
      const neighbor=list.children[j]
      if(delta<0)neighbor.before(card)
      else neighbor.after(card)
      draft.splice(i,1)
      draft.splice(j,0,t)
    }
    const card = h('section','mt-card',h('div','mt-head',icon(glyph),h('strong','',title),
      button('trigger-up','上移',()=>move(-1)),button('trigger-down','下移',()=>move(1)),h('label','',enabled,'启用'),remove))
    card.dataset.triggerId = t.id
    const clock = t.kind === 'daily' || t.kind === 'schedule' ? calendar(t) : t.kind === 'interval' ? interval(t) : null
    card.oninput = e => {
      changed()
      clock?.refresh()
      if (e.target === enabled || e.target.dataset.param === 'window_id') refreshPolicies()
    }
    if (t.kind === 'hotkey') {
      card.append(hotkey(t,pickerOptions))
      if(!t.sharing){
        const box=h('div','mt-review')
        reviews.set(t,box)
        card.append(box)
        card.addEventListener('input',e=>{
          if(!box.contains(e.target))preview()
        })
      }
    }
    if (t.kind === 'startup') card.append(h('small','','下次打开工作台时运行一次。保存、刷新界面和恢复触发时不会运行。'))
    if (clock) card.append(clock.body)
    if (sources[t.kind]) card.append(monitor(t,changed))
    if (t.linkedPresetId!==undefined || item.action?.inputs.length || Object.keys(t.args ?? {}).length) {
      card.append(h('div','ma-trigger',h('strong','','运行参数'),
        actionFields({action:item.action ?? {inputs:[]},node:t,edit:changed,pickers:pickerOptions,linkable:true})))
    }
    card.append(timeLimit(t),error)
    list.append(card)
    return card
  }

  function validate(t) {
    const limit=limitIssue(t)
    if(limit)return limit
    if(t.kind==='startup'&&t.enabled&&draft.some(other=>other!==t&&other.enabled&&other.kind==='startup'))
      return '每个宏只能启用一条启动时运行规则。'
    if (t.drafts?.action) return '请修正运行参数格式。'
    if (t.enabled) {
      const issue = actionIssue(item.action,t.args,false,t.linkedPresetId)
      if (issue) return issue
    }
    if (t.kind === 'hotkey') {
      if(t.window!==undefined&&windowIssue(t.window))return windowIssue(t.window)
      if(t.thresholdMs!==undefined&&(!Number.isInteger(t.thresholdMs)||t.thresholdMs<50||t.thresholdMs>10000))
        return '按键时间需在 50 至 10000 毫秒之间。'
      const parts = t.key.split('+')
      if (!keys.includes(parts.at(-1))) return '请选择主键。'
      if(t.enabled&&t.key===library.settings?.backupStop)return '此键已用于备用急停，请在宏设置中核对。'
      if (t.key === 'Ctrl+Alt+End') return 'Ctrl+Alt+End 用于紧急停止，请换一个组合。'

    }
    if (t.kind === 'interval') return intervalIssue(t)
    if (t.kind === 'daily' || t.kind === 'schedule') return calendarIssue(t)
    if (sources[t.kind]) {
      if (!Number.isInteger(t.intervalMs) || t.intervalMs < 500 || t.intervalMs > 60000)
        return '请输入 500 至 60000 之间的整数毫秒数。'
      if (!t.enabled) return
      const spec = lookup(t)
      if (t.kind==='event' && Object.hasOwn(t.node.args,'cursor')) return '请重新选择事件来源，游标由工作台自动管理。'
      if (!spec) return '检测动作不可用，请检查插件，或停用此触发器。'
      if (bindingIssue(t.node,spec,'probe')) return '检测动作的定义已变化，请核对参数。'
      if (hasVariable(t.node.args)) return '监测时宏还未启动，请使用固定参数。'
      return validateArgs(t.node,spec)
    }
  }

  async function commit() {
    if (dialog.inert) return
    message.textContent=instances.validity.valid?limitIssue(limits)||'':'同宏并发上限应为 1 至 32 的整数。'
    if(message.textContent)return
    let blocked
    for (const [index,t] of draft.entries()) {
      const issue = validate(t)
      if (!issue) continue
      if(archive&&t.enabled&&!validate({...t,enabled:false})){
        blocked??=issue
        continue
      }
      const error = list.children[index].querySelector('.mt-error')
      error.textContent = issue
      error.scrollIntoView({block:'nearest'})
      return
    }
    dialog.inert = true
    try {
      for (const [i,t] of draft.entries()) {
        if (!features.calendar || !t.enabled || t.kind !== 'schedule') continue
        if (!(await request('macro.calendar',t)).empty) continue
        const old = item.triggers?.find(rule => rule.id === t.id)
        if (old?.enabled && ['kind','repeat','date','time','day','weekdays','startDate','endDate']
          .every(key => JSON.stringify(t[key]) === JSON.stringify(old[key]))) continue
        const card = list.children[i]
        const disable = button('trigger-disable-save','停用并保存',() => {
          card.querySelector('[data-role=trigger-enabled]').click()
          commit()
        })
        card.querySelector('.mt-error').replaceChildren('没有匹配日期，请修改日期或',disable)
        card.scrollIntoView({block:'nearest'})
        return
      }
      const saved=structuredClone(draft)
      draft.forEach((rule,i)=>{
        if(reviews.get(rule)?.querySelector('input')?.checked)saved[i].sharing='reviewed'
      })
      const base=await revision()
      const choice=archive&&saved.some(t=>t.enabled)
        ?await reviewArchive({revision:base,macroId:item.id,triggers:saved},blocked,limits.maxRunSeconds)
        :{triggers:saved}
      if(!choice){
        message.textContent='未保存，原来的规则和权限保持不变。'
        return
      }
      await save({...choice,revision:base,maxRunSeconds:limits.maxRunSeconds,
        maxInstances:instances.value===''?undefined:instances.valueAsNumber})
      close()
    } catch (error) { message.textContent = detail(error) }
    finally { dialog.inert = false }
  }

  function applyDefaults(t,spec) {
    const {interval,edge} = spec.macro.trigger
    t.intervalMs = Number.isInteger(interval) && interval >= 500 && interval <= 60000 ? interval : 500
    if(t.kind==='poll')t.edge = edge === 'falling' ? edge : 'rising'
  }
  for (const [kind,[title]] of Object.entries(types)) {
    if(kind==='daily'&&!features.calendar)continue
    const b = button('trigger-add-'+kind,title,() => {
      const t = {id:uuid(),enabled:true,kind}
      if (kind === 'hotkey') Object.assign(t,{key:'F8',sharing:'new'})
      if (kind === 'interval') t.seconds = 60
      if (kind === 'daily') t.time = '09:00'
      if (sources[kind]) {
        const spec=sources[kind][0]
        t.node = node(spec)
        applyDefaults(t,spec)
      }
      draft.push(t)
      refreshPolicies()
      row(t).scrollIntoView({block:'nearest'})
    },'plus')
    if (sources[kind] && !sources[kind].length) {
      b.disabled = true
      b.title = kind==='event'?'请先启用提供事件来源的插件':'当前没有支持监测的动作'
    }
    add.append(b)
  }
  draft.forEach(row)
  preview()
  refreshPolicies()
  dialog.onkeydown = e => e.stopPropagation()
  dialog.oncancel = e => {
    if (dialog.inert || list.inert) e.preventDefault()
    if (list.inert) pickers.stopPicker?.()
  }
  dialog.addEventListener('close',() => {
    runtimeEvents.removeEventListener('catalog',refresh)
    dialog.remove()
  })
  document.body.append(dialog)
  dialog.showModal()
  return dialog
}


export function triggerSettings({library,monitoring,path,dialog,describeTrigger,edit,save,tools=[]}){
  const settings={...library.settings}
  const limits=new Map()
  const error=h('p','mt-error')
  error.role='alert'
  const body=h('div','mt-settings')
  const current=monitoring.stopKeys?.join('、')||'暂无（运行或启用触发后注册）'
  body.append(h('strong','','全局急停 · Ctrl+Alt+End'),h('p','','当前已注册 '+current),
    h('p','','急停会停止运行和录制，暂停自动触发。重新打开后仍需手动恢复。'))
  const keysToSave=[]
  for(const [field,role,title] of [
    ['backupStop','backup','备用急停键'],
    ['pauseTriggersKey','pause-triggers','暂停触发'],
    ['pauseRunsKey','pause-runs','暂停全部运行'],
    ['resumeRunsKey','resume-runs','恢复全部运行'],
    ['stopRunsKey','stop-runs','停止全部运行']
  ]){
    const parts=settings[field]?.split('+')??[]
    const mods=modifiers.map(name=>input(role+'-'+name.toLowerCase(),'checkbox',parts.includes(name),changed))
    const main=select(role,title,[['','不设置'],...keys.map(k=>[k,k])],parts.at(-1)??'',changed)
    body.append(h('div','mt-line',title,...mods.map((m,i)=>h('label','',m,modifiers[i])),main))
    const failure=monitoring.controlErrors?.[settings[field]]
    if(failure)body.append(h('p','',failure))
    keysToSave.push(()=>{
      if(main.value)settings[field]=[...modifiers.filter((_,i)=>mods[i].checked),main.value].join('+')
      else delete settings[field]
    })
  }
  body.append(h('p','','暂停与恢复运行键需成对设置。全局恢复保留单独暂停。暂停触发后请在标题栏恢复。控制键与触发器同键时先处理控制。'))
  const review=h('div','mt-inherit')
  let reviewed
  const defaults=defaultEditor(library,tools,path,changed)
  body.append(defaults.panel)
  const controls=[]
  const rows=[]
  const parents=new Map(library.items.map(m=>[m.id,m]))
  function changed(){
    review.replaceChildren()
    reviewed=undefined
    for(const {open} of rows)open.disabled=true
    for(const {item,label} of rows){
      let cur=item
      while(cur&&(limits.has(cur)?limits.get(cur):cur.maxInstances)===undefined)cur=parents.get(cur.parent)
      const n=cur?(limits.has(cur)?limits.get(cur):cur.maxInstances):settings.maxInstances??1
      label.textContent='并发 '+n+' · '+(cur?cur.name:'宏默认')
    }
  }
  function field(item){
    const el=input('max-instances','number',(item??settings).maxInstances??'',n=>{
      const value=el.value===''?undefined:n
      if(item)limits.set(item,value)
      else settings.maxInstances=value
      changed()
    })
    el.min=1
    el.max=32
    el.placeholder=item?'继承':'1'
    el.ariaLabel=(item?.name??'默认')+'并发上限'
    controls.push(el)
    return el
  }
  body.append(h('label','mt-line','同宏默认并发上限',field(null)),h('p','','范围 1～32。留空跟随上级。修改设置后请先保存，再编辑触发器。'))
  for(const m of library.items){
    const label=h('small')
    const open=button('manage-rules','编辑触发器',()=>{d.close();edit(m)})
    open.hidden=m.kind!=='macro'
    rows.push({item:m,label,open})
    const row=h('section','mt-card',h('strong','',path(m).join(' / ')),h('div','mt-line',field(m),label,open))
    for(const t of m.triggers??[])row.append(h('p','',describeTrigger(t)+' · '+(!t.enabled?'已停用':monitoring.errors[t.id]??(monitoring.paused?'已暂停':'已启用'))))
    body.append(row)
  }
  changed()
  for(const {open} of rows)open.disabled=false
  const submit=button('save-settings','保存设置',async()=>{
    if(controls.some(el=>!el.validity.valid)){error.textContent='并发上限应为 1 至 32 的整数。';return}
    for(const apply of keysToSave)apply()
    d.inert=true
    try{
      if(!defaults.valid())return
      const draft=defaults.draft()
      const changes=previewDefaults(draft,tools,walkSteps,validateArgs)
      if(changes.length&&reviewed!==JSON.stringify(changes)){
        reviewed=JSON.stringify(changes)
        review.replaceChildren(h('strong','','以下步骤将改变，包含自动触发和被调用的步骤。再次保存确认。'),
          ...changes.map(line=>h('p','',line)))
        review.scrollIntoView({block:'nearest'})
        return
      }
      if(draft.settings.actionDefaults)settings.actionDefaults=draft.settings.actionDefaults
      await save(library,settings,limits,draft)
      d.close()
    }
    catch(e){error.textContent=detail(e)}
    finally{d.inert=false}
  })
  const d=dialog('宏设置与触发管理',body,review,error,h('footer','',button('cancel-settings','取消',()=>d.close()),submit))
}
