// Only plain presentation data is projected from a plugin's own catalog entry.
// A refresh replaces the whole registry, including removed or disabled plugins.
const plugins = new Map()
const object = v => v && typeof v === 'object' && !Array.isArray(v)
const own = (o,k) => object(o) && typeof k === 'string' && Object.hasOwn(o,k) ? o[k] : undefined
const text = (v,n=200) => typeof v === 'string' && v.length<=n ? v.trim() : ''
const reserved = new Set(['__proto__','constructor','prototype','$var','$window'])
const builtins = new Set(['bindings','image-picker','window-picker','rows','multiline'])

export function setUIContributions(catalog) {
  plugins.clear()
  for (const p of catalog) {
    if (p?.enabled!==true || p.compatible===false || !p.name) continue
    plugins.set(p.name,{editors:p.editors,views:p.views})
  }
}

function declaration(spec,category,id) {
  if (!text(id,80) || reserved.has(id) || /[/:\\]/.test(id)) return
  const value = own(plugins.get(spec.plugin)?.[category],id)
  if (object(value)) return value
}

// Host-owned slots. Return plain text only, never plugin-provided DOM, styles
// or events. These views are also available to plugins without macro actions.
export function pluginViews(name,target) {
  if (target!=='plugin.details' && target!=='plugin.sidebar') return []
  const views=plugins.get(name)?.views
  if (!object(views)) return []
  const result=[]
  for (const id of Object.keys(views)) {
    const view=declaration({plugin:name},'views',id)
    if (view?.target!==target) continue
    const title=text(view.title,60),description=text(view.description,500)
    const steps=Array.isArray(view.steps)?view.steps.slice(0,8).map(s=>text(s,160)).filter(Boolean):[]
    if (title && (description || steps.length)) result.push({title,description,steps})
    if (result.length===4) break
  }
  return result
}
const safe = n => Number.isFinite(n) && Math.abs(n)<=Number.MAX_SAFE_INTEGER

export function fieldEditor(spec,key,rule) {
  const id = own(spec.macro?.editors,key)
  if (builtins.has(id)) return {type:id}
  const editor = declaration(spec,'editors',id)
  if (!editor || Object.hasOwn(rule,'const')) return {}
  const {type,labels,step=1} = editor
  if (type==='select') {
    if (Array.isArray(rule.enum) && rule.enum.every(v=>v===null || typeof v!=='object') &&
        Array.isArray(labels) && labels.length===rule.enum.length && labels.every(v=>text(v,80)))
      return {type,labels:labels.map(v=>v.trim())}
    return {}
  }
  if (rule.enum!==undefined) return {}
  if (type==='slider') {
    const {minimum,maximum} = rule
    if (['integer','number'].includes(rule.type) && [minimum,maximum,step].every(safe) &&
        minimum<maximum && step>0 && step<=maximum-minimum && safe((maximum-minimum)/step) &&
        (rule.type!=='integer' || [minimum,maximum,step].every(Number.isInteger)) &&
        rule.exclusiveMinimum===undefined && rule.exclusiveMaximum===undefined)
      return {type,minimum,maximum,step}
  }
  if (rule.type==='string' && ['text','multiline','path','color'].includes(type))
    return {type,placeholder:text(editor.placeholder)}
  return {}
}

// Group only real fields. Keep the original order for everything not assigned
// to a section so a bad declaration can never remove a required input.
export function formView(spec,fields,valid) {
  const view = declaration(spec,'views',spec.macro?.view)
  if (!view || view.target!==undefined && view.target!=='macro.form') return {sections:[{fields}],presets:[]}
  const known = new Map(fields.map(f=>[f.key,f]))
  const remaining = new Map(known)
  const sections = [], presets = []
  if (Array.isArray(view.groups)) for (const group of view.groups.slice(0,32)) {
    const title = text(group?.title,80)
    if (!title || !Array.isArray(group.fields)) continue
    const members = []
    for (const key of group.fields) {
      if (remaining.delete(key)) members.push(known.get(key))
    }
    if (members.length) sections.push({title,description:text(group.description,500),fields:members})
  }
  if (remaining.size) sections.push({title:sections.length?'其他参数':'',fields:[...remaining.values()]})
  if (Array.isArray(view.presets)) for (const preset of view.presets.slice(0,16)) {
    const title = text(preset?.title,60)
    if (!title || !object(preset.values)) continue
    const entries = Object.entries(preset.values)
    if (!entries.length || entries.length>32 || !entries.every(([key,value])=>{
      const field = known.get(key)
      if (!field || field.windowTitle || field.whole || reserved.has(key) || Object.hasOwn(field.rule,'const')) return false
      if (!['string','integer','number','boolean'].includes(field.rule.type)) return false
      if (!(typeof value==='boolean' || safe(value) || typeof value==='string' && value.length<=1024)) return false
      // Single-line inputs drop line breaks without changing the saved value.
      if (typeof value==='string' && /[\r\n]/.test(value) && fieldEditor(spec,key,field.rule).type!=='multiline') return false
      return valid(field,value)
    })) continue
    presets.push({title,values:Object.fromEntries(entries)})
  }
  return {description:text(view.description,500),sections,presets}
}
