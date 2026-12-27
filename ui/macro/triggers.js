import {h, icon} from '../dom.js'
import {detail, tool} from '../ai/controls.js'
import {macroPolicies} from '../ai/tools.js'
import {runtimeEvents} from '../protocol.js'
import {fields, validateArgs} from './fields.js'
import {actionFields, actionIssue} from './action.js'
import {button, canProbe, toolNode, sameDefinition} from './steps.js'

const types = {
  hotkey: ['全局热键','keyboard'],
  interval: ['间隔','clock'],
  daily: ['每天','clock'],
  poll: ['条件监测','scan'],
}
const modifiers = ['Ctrl','Alt','Shift']
const functionKeys = Array.from({length:24},(_,i) => 'F'+(i+1))
const keys = [...functionKeys,...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789',
  'Space','Enter','Tab','Backspace','Insert','Delete','Home','End','PageUp','PageDown',
  'ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Esc',...Array.from('0123456789',n => 'Numpad'+n)]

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

function hotkey(t) {
  const line = h('div','mt-line')
  const parts = t.key.split('+')
  const hint = h('small','','单键会全局占用，暂停触发可恢复输入。')
  const update = () => {
    t.key = modifiers.filter((_,i) => checks[i].checked).concat(key.value).join('+')
    hint.hidden = t.key !== key.value
  }
  const checks = modifiers.map(name => input(name.toLowerCase(),'checkbox',parts.includes(name),update))
  const key = select('key','主键',keys.map(k => [k,k]),parts.at(-1),update)
  checks.forEach((check,i) => line.append(h('label','',check,modifiers[i])))
  hint.hidden = parts.length > 1
  line.append('+',key,hint)
  return line
}

function hasVariable(value) {
  return value && typeof value === 'object' && (Object.hasOwn(value,'$var') || Object.values(value).some(hasVariable))
}

// The window picker opens a second modal. Neither dialog edits the saved item.
export function editTriggers({item,library,uuid,tools,pickers,errors,save}) {
  const draft = structuredClone(item.triggers ?? [])
  const monitors = tools.filter(canProbe)
  const lookup = n => monitors.find(s => s.plugin === n?.plugin && s.server === n.server && s.rawName === n.rawName)
  const node = s => toolNode(s,uuid())
  const dialog = h('dialog'), list = h('div','mt-list'), add = h('div','mt-add')
  dialog.id = 'macro-triggers'
  dialog.ariaLabel = '触发器'
  const close = () => dialog.close()
  const heading = h('div','dialog-title',h('h2','','触发器'),h('span','',item.name),tool('close','关闭',close))
  const message = h('p','mt-error')
  message.role = 'alert'
  const submit = button('trigger-save','保存',commit)
  submit.className = 'primary'
  const footer = h('footer','',button('trigger-cancel','取消',close),submit)
  const policyRows = h('div','mt-policies')
  const policies = h('details','mt-permissions',h('summary','','工具授权'),
    h('p','','调整后立即生效，适用于所有宏和对话。取消编辑不会撤销授权更改。'),policyRows)
  function refreshPolicies() {
    const probes = draft.filter(t=>t.kind==='poll' && t.enabled).map(t=>t.node)
    const rows = macroPolicies([...probes,...item.steps],library.items)
    policyRows.replaceChildren(...rows)
    policies.hidden = !rows.length
  }
  const refresh = () => queueMicrotask(refreshPolicies)
  runtimeEvents.addEventListener('catalog',refresh)
  dialog.append(heading,h('p','','工作台在托盘时也能触发。不同宏可同时运行，同一宏在运行时忽略重复触发。'),add,list,
    policies,h('div','mt-approval'),message,footer)

  // Keep the approval buttons accessible while a picker is pending.
  const pickerOptions = {...pickers,noBindings:true}
  for (const key of ['pickWindow','pickControl','pickFile']) if (pickers[key]) pickerOptions[key] = async (...args) => {
    const controls = [heading,add,list,policies,footer]
    for (const el of controls) el.inert = true
    try { return await pickers[key](...args) }
    finally { for (const el of controls) el.inert = false }
  }

  function poll(t,changed) {
    const body = h('div','mt-monitor')
    const spec = lookup(t.node)
    const options = monitors.map(s => [s.name,s.title || s.rawName])
    if (!spec) options.unshift(['',(t.node?.title || '检测工具')+'（不可用）'])
    const choice = select('tool','检测动作',options,spec?.name ?? '',name => {
      if (!name) return
      const next = monitors.find(s => s.name === name)
      t.node = node(next)
      applyDefaults(t,next)
      refreshPolicies()
      changed()
      body.replaceWith(poll(t,changed))
    })
    if (!spec) choice.options[0].disabled = true
    const edge = select('edge','触发条件',[['rising','出现时'],['falling','消失时']],t.edge,v => t.edge = v)
    const interval = input('interval-ms','number',t.intervalMs,v => t.intervalMs = v)
    interval.min = 500
    interval.max = 60000
    body.append(h('div','mt-line',choice,edge,h('label','','每隔',interval,'毫秒检测一次')))
    if (spec) {
      if (!sameDefinition(t.node,spec)) {
        body.append(button('trigger-adopt','核对参数后采用新定义',() => {
          t.node.definition = spec.definition
          changed()
          body.replaceWith(poll(t,changed))
        }))
      }
      body.append(fields(t.node,spec,changed,pickerOptions))
    }
    body.append(h('p','','首次检测只记录状态。请提前授权检测动作，监测窗口还需授权「列出窗口」。需要逐次确认时，监测不会运行。'))
    return body
  }

  function row(t) {
    const [title,glyph] = types[t.kind]
    const error = h('p','mt-error',t.enabled && (errors?.[t.id] || actionIssue(item.action,t.args)) || '')
    error.role = 'alert'
    const changed = () => { error.textContent = '' }
    const enabled = input('enabled','checkbox',t.enabled,v => t.enabled = v)
    const remove = tool('trash','删除'+title,() => {
      draft.splice(draft.indexOf(t),1)
      card.remove()
      refreshPolicies()
    })
    remove.dataset.role = 'trigger-delete'
    const card = h('section','mt-card',h('div','mt-head',icon(glyph),h('strong','',title),
      h('label','',enabled,'启用'),remove))
    card.dataset.triggerId = t.id
    card.oninput = e => {
      changed()
      if (e.target === enabled || e.target.dataset.param === 'window_id') refreshPolicies()
    }
    if (t.kind === 'hotkey') card.append(hotkey(t))
    if (t.kind === 'interval') {
      const seconds = input('seconds','number',t.seconds,v => t.seconds = v)
      seconds.min = 1
      seconds.max = 86400
      card.append(h('label','mt-line','每隔',seconds,'秒启动一次'))
    }
    if (t.kind === 'daily') card.append(h('label','mt-line','本机时间',input('time','time',t.time,v => t.time = v),'启动'))
    if (t.kind === 'poll') card.append(poll(t,changed))
    if (item.action?.inputs.length || Object.keys(t.args ?? {}).length) {
      card.append(h('div','ma-trigger',h('strong','','运行参数'),
        actionFields({action:item.action ?? {inputs:[]},node:t,edit:changed,pickers:pickerOptions})))
    }
    card.append(error)
    list.append(card)
    return card
  }

  function validate(t) {
    if (t.drafts?.action) return '请修正运行参数格式。'
    if (t.enabled) {
      const issue = actionIssue(item.action,t.args)
      if (issue) return issue
    }
    if (t.kind === 'hotkey') {
      const parts = t.key.split('+')
      if (!keys.includes(parts.at(-1))) return '请选择主键。'
      if (t.key === 'Ctrl+Alt+End') return 'Ctrl+Alt+End 用于紧急停止，请换一个组合。'
      if (t.enabled) {
        for (const macro of library.items) {
          const entries = macro.id === item.id ? draft : macro.triggers ?? []
          if (entries.some(other => other !== t && other.enabled && other.kind === 'hotkey' && other.key === t.key))
            return t.key+' 已绑定到「'+macro.name+'」。'
        }
      }
    }
    if (t.kind === 'interval' && (!Number.isInteger(t.seconds) || t.seconds < 1 || t.seconds > 86400))
      return '请输入 1 至 86400 之间的整数秒数。'
    if (t.kind === 'daily' && !/^([01]\d|2[0-3]):[0-5]\d$/.test(t.time)) return '请填写每天启动的时刻。'
    if (t.kind === 'poll') {
      if (!Number.isInteger(t.intervalMs) || t.intervalMs < 500 || t.intervalMs > 60000)
        return '请输入 500 至 60000 之间的整数毫秒数。'
      if (!t.enabled) return
      const spec = lookup(t.node)
      if (!spec) return '检测动作不可用，请检查插件，或停用此触发器。'
      if (!sameDefinition(t.node,spec)) return '检测动作的定义已变化，请核对参数。'
      if (hasVariable(t.node.args)) return '监测时宏还未启动，请使用固定参数。'
      return validateArgs(t.node,spec)
    }
  }

  async function commit() {
    if (dialog.inert) return
    for (const [index,t] of draft.entries()) {
      const issue = validate(t)
      if (!issue) continue
      const error = list.children[index].querySelector('.mt-error')
      error.textContent = issue
      error.scrollIntoView({block:'nearest'})
      return
    }
    dialog.inert = true
    try {
      if (await save(structuredClone(draft))) close()
      else message.textContent = '保存失败，请检查宏库并重试。'
    } catch (error) { message.textContent = detail(error) }
    finally { dialog.inert = false }
  }

  function applyDefaults(t,spec) {
    const {interval,edge} = spec.macro.trigger
    t.intervalMs = Number.isInteger(interval) && interval >= 500 && interval <= 60000 ? interval : 500
    t.edge = edge === 'falling' ? edge : 'rising'
  }
  for (const [kind,[title]] of Object.entries(types)) {
    const b = button('trigger-add-'+kind,title,() => {
      const t = {id:uuid(),enabled:true,kind}
      if (kind === 'hotkey') t.key = 'F8'
      if (kind === 'interval') t.seconds = 60
      if (kind === 'daily') t.time = '09:00'
      if (kind === 'poll') {
        t.node = node(monitors[0])
        applyDefaults(t,monitors[0])
      }
      draft.push(t)
      refreshPolicies()
      row(t).scrollIntoView({block:'nearest'})
    },'plus')
    if (kind === 'poll' && !monitors.length) {
      b.disabled = true
      b.title = '当前没有支持监测的动作'
    }
    add.append(b)
  }
  draft.forEach(row)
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
