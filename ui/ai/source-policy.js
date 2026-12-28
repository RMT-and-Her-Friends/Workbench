import {h} from '../dom.js'
import {macroToolSteps} from '../macro/action-links.js'
import {toolIdentity} from '../macro/tool-definition.js'

export const sources = {chat:'对话',macro:'宏与监测',recording:'录制',view:'插件视图'}
export const modes = {auto:'自动判断',prompt:'每次询问',writes:'仅写入询问',approve:'始终允许'}
export const help = {
  chat:'勾选只决定本次对话可以申请哪些工具。右侧授权对所有对话生效，允许后结果可能发送至模型服务。',
  macro:'普通操作按宏信任范围执行。逐次询问会阻止后台运行，禁止始终优先。',
  recording:'录制时仍需明确勾选本次采集的内容和来源。回放录制生成的步骤时使用「宏与监测」授权。',
  view:'仅用于插件视图调用本插件的工具。自动判断时，本机只读或明确声明无破坏性的本地操作直接执行，其他操作先核对参数。',
  global:'禁用对所有来源生效。解除后恢复各来源原有策略。插件禁用优先于单个工具的设置。',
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
    const result = spec.blocked ? '禁用' : spec.confirm === 'question' ? '选择' : source==='macro'&&spec.strict===false ? '按宏核对' : source==='view'&&spec.ordinaryView&&spec.strict===false ? '允许' : spec.approval ? '询问' : '允许'
    if (current === 'inherit') options.inherit = '继承 · '+result
    title = '继承插件默认「'+modes[scoped(plugin,source).policy]+'」。'
    if (spec.confirm === 'question') title += '此工具始终需要你回答问题。'
  }
  if (blocked && !global) title = '请先在「全局禁用」中解除禁用。'
  if (!plugin.enabled) title = '启用插件后可设置授权。'
  return {current,disabled,title,options}
}

// Match the original rule, not a title or model alias. A tool exception
// belongs to its own review even when its plugin default is also pending.
export function migrationRows(rules,plugins,tools,items) {
  const byIdentity = new Map(), overrides = new Map(), defaults = new Map()
  const rows = rules.map(rule => {
    const plugin = plugins.get(rule.plugin)
    const spec = rule.tool && tools.find(t => t.plugin === rule.plugin && t.policyKey === rule.tool)
    const valid = !!plugin?.enabled && plugin.stamp === rule.stamp && (!rule.tool || !!spec && spec.definition === rule.definition)
    const row = {rule,spec,valid,affected:new Set()}
    if (rule.tool) overrides.set(JSON.stringify([rule.plugin,rule.tool]),row)
    else defaults.set(rule.plugin,row)
    return row
  })
  for (const spec of tools) {
    if (!spec.legacyApproval) continue
    const row = overrides.get(JSON.stringify([spec.plugin,spec.policyKey])) ?? defaults.get(spec.plugin)
    if (row) byIdentity.set(toolIdentity(spec),row)
  }
  for (const item of items ?? []) {
    const triggers = item.triggers?.filter(t => t.enabled)
    if (item.kind !== 'macro' || !triggers?.length) continue
    const probes = triggers.map(t => t.node).filter(Boolean)
    for (const step of macroToolSteps([...probes,...item.steps],items)) {
      byIdentity.get(toolIdentity(step))?.affected.add(item)
    }
  }
  return rows
}

export function migrationDialog(review,save) {
  const later = h('button','','稍后处理')
  later.dataset.role = 'policy-later'
  later.autofocus = true
  const list = h('div','legacy-list')
  const error = h('p','server-error')
  const dialog = h('dialog','policy-migration',h('h2','','核对旧版工具授权'),
    h('p','','旧版授权没有区分调用来源。请先核对自动触发的宏，再逐项选择保留范围。未选范围改为每次询问，已有的新设置优先。暂不处理时，依赖旧授权的监测或定时任务可能暂停。'),
    list,error,h('footer','',later))
  dialog.ariaLabel = '核对旧版工具授权'
  dialog.dataset.role = 'policy-migration'
  document.body.append(dialog)
  let data,library,offered = false,saving = false
  const selections = new Map()
  later.onclick = () => dialog.close()
  dialog.onclose = () => selections.clear()
  dialog.oncancel = e => { if (saving) e.preventDefault() }
  function entry({rule,spec,affected,valid}) {
    const name = rule.tool ? spec ? spec.server+' / '+spec.rawName : '工具标识 '+rule.tool : '插件默认'
    const title = h('strong','',h('bdi','',rule.plugin+' · '+name),' · '+modes[rule.mode])
    const scope = h('div','legacy-choices')
    const row = h('section','',title)
    row.dataset.plugin = rule.plugin
    if (rule.tool) row.dataset.tool = rule.tool
    if (!valid) row.append(h('p','legacy-impact','插件或工具已变更、未启用或不可用。可稍后重新核对，或放弃此旧授权。'))
    if (!library()) row.append(h('p','legacy-impact','宏库未能加载，无法核对自动触发的宏。请先重新读取宏库。'))
    else if (affected.size) row.append(h('p','legacy-impact','可能受影响的自动触发宏　',
      ...[...affected].map(m => h('bdi','',m.name+'（'+m.id+'） '))))
    else if (valid) row.append(h('p','','在当前可用工具中，未发现依赖这条授权的已启用触发器。'))
    const submit = h('button','','')
    submit.dataset.role = 'policy-migrate'
    // Saving one rule refreshes the entire catalog. Retain unfinished choices
    // only for identical, still-current rules in the same review.
    const key = JSON.stringify([rule.plugin,rule.stamp,rule.tool,rule.definition,rule.mode])
    if (!valid) selections.delete(key)
    const keep = selections.get(key) ?? new Set()
    const sync = () => {
      submit.textContent = keep.size ? '保留所选范围' : '放弃旧授权'
      submit.disabled = !library()
    }
    if (valid) for (const [source,label] of Object.entries(sources)) {
      const input = h('input')
      input.type = 'checkbox'
      input.value = source
      input.checked = keep.has(source)
      input.onchange = () => {
        if (input.checked) keep.add(source)
        else keep.delete(source)
        selections.set(key,keep)
        sync()
      }
      scope.append(h('label','',input,label))
    }
    sync()
    submit.onclick = async () => {
      if (saving || !submit.isConnected) return
      saving = list.inert = later.disabled = true
      error.textContent = ''
      try {
        const message = await save({...rule,source:'legacy',keep:[...keep]})
        if (message) error.textContent = message
      } finally {
        saving = list.inert = later.disabled = false
      }
    }
    scope.append(submit)
    row.append(scope)
    return row
  }
  function open() {
    offered = true
    error.textContent = ''
    const {rules,plugins,tools} = data
    list.replaceChildren(...migrationRows(rules,plugins,tools,library()).map(entry))
    if (!dialog.open) dialog.showModal()
  }
  review.onclick = open
  function update() {
    if (!data) return
    review.disabled = !library
    review.hidden = !data.rules.length
    review.textContent = '旧授权 · '+data.rules.length
    if (review.hidden) {
      dialog.close()
      list.replaceChildren()
    }
    else if (library && (!offered || dialog.open)) open()
  }
  return {
    catalog(next) { data = next; update() },
    library(getItems) { library = getItems; update() },
  }
}
