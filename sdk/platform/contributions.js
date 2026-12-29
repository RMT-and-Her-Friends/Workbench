// Only plain presentation data is projected from a plugin's own catalog entry.
// A refresh replaces the whole registry, including removed or disabled plugins.
const plugins = new Map()
const object = v => v && typeof v === 'object' && !Array.isArray(v)
const own = (o,k) => object(o) && typeof k === 'string' && Object.hasOwn(o,k) ? o[k] : undefined
const text = (v,n=200) => typeof v === 'string' && v.length<=n ? v.trim() : ''
const reserved = new Set(['__proto__','constructor','prototype'])

export function setUIContributions(catalog) {
  plugins.clear()
  for (const p of catalog) {
    if (p?.enabled!==true || p.compatible===false || !p.name) continue
    plugins.set(p.name,{editors:p.editors,views:p.views})
  }
}

export function contribution(plugin,category,id) {
  if (!text(id,80) || reserved.has(id) || /[/:\\]/.test(id)) return
  const value = own(plugins.get(plugin)?.[category],id)
  if (object(value)) return value
}

// Host-owned slots. Return plain text only, never plugin-provided DOM, styles
// or events.
export function pluginViews(name,target) {
  if (target!=='plugin.details' && target!=='plugin.sidebar') return []
  const views=plugins.get(name)?.views
  if (!object(views)) return []
  const result=[]
  for (const id of Object.keys(views)) {
    const view=contribution(name,'views',id)
    if (view?.target!==target) continue
    const title=text(view.title,60),description=text(view.description,500)
    const steps=Array.isArray(view.steps)?view.steps.slice(0,8).map(s=>text(s,160)).filter(Boolean):[]
    if (title && (description || steps.length)) result.push({title,description,steps})
    if (result.length===4) break
  }
  return result
}
