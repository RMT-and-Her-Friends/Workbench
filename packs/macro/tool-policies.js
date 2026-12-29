import {h} from '../../sdk/core.js'
import {scoped,policyItems,policyModes as modes,policySources as sources} from '../../sdk/workspace.js'
import {macroToolSteps} from './tool-dependencies.js'
import {toolIdentity} from './tool-definition.js'

let automationSource

// Show only macro dependencies, including submacros and monitoring probes.
export function macroPolicies(steps,items) {
  const used = new Set()
  const tools=policyItems(automationSource)
  for (const n of macroToolSteps(steps,items)) {
    const spec=tools.find(t=>!!t.metadata?.['local.rmt.flows.v1']===(n.kind==='flow')&&
      t.plugin===n.plugin&&t.server===n.server&&t.rawName===n.rawName)
    if(spec)used.add(spec)
  }
  return [...used].map(item => {
    const access = scoped(item,automationSource)
    const status = access.blocked ? '全局禁用' : access.strict ? '要求逐次询问，无法自动化' : '可用'
    const row = h('label','mt-policy',h('span','',item.title),h('small','',status))
    row.title = item.plugin+' / '+item.rawName
    return row
  })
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
    h('p','','旧版授权没有绑定调用包。请先核对自动触发的宏，再为当前调用包逐项确认。未选范围改为每次询问，已有的新设置优先。暂不处理时，依赖旧授权的监测或定时任务可能暂停。'),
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
    for(const id of keep)if(!Object.hasOwn(sources,id)||spec&&!spec.policyScopes?.includes(id))keep.delete(id)
    const sync = () => {
      submit.textContent = keep.size ? '保留所选范围' : '放弃旧授权'
      submit.disabled = !library()
    }
    if (valid) for (const [source,label] of Object.entries(sources)) {
      if(spec&&!spec.policyScopes?.includes(source))continue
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
    list.replaceChildren(...migrationRows(rules,plugins,tools.map(spec=>scoped(spec,automationSource)),library()).map(entry))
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
    catalog(next) { automationSource=next.source;data = next; update() },
    library(getItems) { library = getItems; update() },
  }
}
