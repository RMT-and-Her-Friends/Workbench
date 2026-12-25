import {config} from '../resources.js'
import {clamp,validContributionId} from '../core/services.js'
import {newId} from './groups.js'

const {layout:defaults,limits} = config
export const zones = Object.keys(defaults.sections)
const stack = (tabs,active=tabs[0],id=newId('dock')) => ({id,tabs,active})
const zoneState = (zone,open) => zone === 'main' ? {hidden:!open} : {[zone==='aux'?'aux':'panel']:open}

function restore(saved,known) {
  const state = {...defaults}
  for (const [id,def] of Object.entries(defaults)) {
    const value = saved?.[id]
    if (typeof value !== typeof def || typeof def === 'object') continue
    if (id === 'dock' && !['bottom','left','right'].includes(value)) continue
    if (typeof def === 'number' && !Number.isFinite(value)) continue
    state[id] = value
  }
  const valid = id => known.has(id) || validContributionId(id)
  if (Array.isArray(saved?.hiddenViews)) state.hiddenViews = [...new Set(saved.hiddenViews.filter(valid))]
  if (Array.isArray(saved?.activity)) {
    state.activity = [...new Set(saved.activity.filter(valid))]
  }
  const source = saved?.sections
  if (!zones.every(z => Array.isArray(source?.[z]))) return state
  const sections = {}, seen = new Set()
  for (const zone of zones) {
    sections[zone] = []
    const groups = source[zone]
    for (const item of groups) {
      if (!Array.isArray(item?.tabs)) return state
      const tabs = []
      for (const id of item.tabs) {
        if (!valid(id) || seen.has(id)) continue
        seen.add(id)
        tabs.push(id)
      }
      if (!tabs.length) continue
      const group = stack(tabs,tabs.includes(item.active)?item.active:tabs[0],item.id)
      if (Number.isFinite(item.height)) group.height = clamp(item.height,limits.viewMinHeight,config.window.height)
      sections[zone].push(group)
    }
  }
  if ([...known].every(id => seen.has(id))) state.sections = sections
  return state
}

export class Layout {
  constructor(events, saved) {
    this.events = events
    this.defaults = defaults
    this.known = [...defaults.activity]
    this.knownSet = new Set(this.known)
    this.values = restore(saved,this.knownSet)
    this.saved = saved?.saved ? restore(saved.saved,this.knownSet) : null
    this.zen = false
    this.index()
  }
  index() {
    this.owners = new Map()
    this.containers = new Map()
    this.shown = new Map()
    const hidden = new Set(this.values.hiddenViews)
    const known = this.knownSet
    this.renderGroups = {}
    for (const zone of zones) {
      const rows = this.renderGroups[zone] = []
      for (const group of this.values.sections[zone]) {
        this.containers.set(group.id,{zone,group})
        for (const id of group.tabs) this.owners.set(id,{zone,group})
        const tabs = group.tabs.filter(id => known.has(id) && !hidden.has(id))
        if (!tabs.length) continue
        const row = {...group,tabs,active:tabs.includes(group.active)?group.active:tabs[0]}
        rows.push(row)
        for (const id of tabs) this.shown.set(id,row)
      }
    }
  }
  serialize() { return {...this.values,saved:this.saved} }
  store() {
    this.saved = restore(this.values,this.knownSet)
    this.events.emit('session')
    this.events.emit('context')
  }
  focusMode(on = !this.zen) {
    if (on === this.zen) return
    this.zen = on
    this.events.emit('layout',['zen'])
  }
  update(patch) {
    const changed = Object.keys(patch).filter(k => this.values[k] !== patch[k])
    if (this.zen && Object.keys(patch).some(k => ['hidden','panel','aux','rail'].includes(k))) {
      this.zen = false
      changed.push('zen')
    }
    if (!changed.length) return
    Object.assign(this.values,patch)
    if (changed.some(k => ['sections','hiddenViews'].includes(k))) this.index()
    this.events.emit('layout',changed)
    this.events.emit('context')
    this.events.emit('session')
  }
  zone(id) { return this.owners.get(id)?.zone }
  group(id) { return this.owners.get(id)?.group }
  hide(id) {
    const zone = this.zone(id)
    if (!zone || !this.shown.has(id)) return
    const last = this.renderGroups[zone].every(g => g.tabs.every(tab => tab===id))
    this.update({hiddenViews:[...this.values.hiddenViews,id],...(last && zoneState(zone,false))})
  }
  isOpen(zone) {
    return !this.zen && (zone === 'main' ? !this.values.hidden : zone === 'aux' ? this.values.aux : this.values.panel)
  }
  visible(id) {
    const group = this.shown.get(id)
    return !!group && group.active === id && this.isOpen(this.zone(id))
  }
  saveHeight(id,height) {
    const zone = this.zone(id)
    if (!zone) return
    const sections = {...this.values.sections}
    sections[zone] = sections[zone].map(g => g.tabs.includes(id) ? {...g,height} : g)
    this.values.sections = sections
    this.index()
    this.events.emit('session')
  }
  show(id,toggle=false) {
    if (!this.knownSet.has(id)) return
    const zone = this.zone(id) || 'main'
    const s = this.values
    const patch = zoneState(zone,!(toggle && this.visible(id)))
    if (s.hiddenViews.includes(id)) patch.hiddenViews = s.hiddenViews.filter(k=>k!==id)
    const group = this.group(id)
    if (!group) {
      const first = s.sections[zone][0]
      this.move(id,zone,first?.active,'join')

      return
    }
    if (group.active !== id) {
      patch.sections = {...s.sections,[zone]:s.sections[zone].map(g =>
        g === group ? {...g,active:id} : g)}
    }
    this.update(patch)
  }
  // Move the complete container, including inactive, hidden and late-bound tabs.
  moveContainer(id,zone,anchor,after=false,bottomEdge=false) {
    const source = this.containers.get(id)
    if (!source || !zones.includes(zone)) return
    const target = anchor && this.group(anchor)
    if (target && (target===source.group || this.zone(anchor)!==zone)) return
    const sections = {...this.values.sections}
    sections[source.zone] = sections[source.zone].filter(group=>group!==source.group)
    const list = sections[zone] = [...sections[zone]]
    list.splice(target ? list.indexOf(target)+Number(after) : list.length,0,source.group)
    this.commitMove(sections,source.zone,zone,bottomEdge)
  }
  // Every view has one owner. Compute removal and insertion as one layout change
  // so mounted views never observe a transient duplicate or missing tab.
  move(id,zone,anchor,placement='before',bottomEdge=false) {
    if (!this.knownSet.has(id) || !zones.includes(zone)) return
    const owner = this.zone(id), source = this.group(id)
    const target = anchor && this.group(anchor)
    if (target && this.zone(anchor) !== zone) return
    const joining = ['join','left','right'].includes(placement)
    if (target && target === source && (source.tabs.length===1 || (anchor===id && joining))) return
    const sections = {...this.values.sections}
    if (owner) sections[owner] = [...sections[owner]]
    if (owner !== zone) sections[zone] = [...sections[zone]]
    let destination = target
    if (source) {
      const at = sections[owner].indexOf(source)
      const tabs = source.tabs.filter(tab => tab !== id)
      if (tabs.length) {
        const remaining = {...source,tabs,active:source.active===id ? tabs[0] : source.active}
        sections[owner][at] = remaining
        if (source === target) destination = remaining
      } else sections[owner].splice(at,1)
    }
    const groups = sections[zone], index = groups.indexOf(destination)
    if (joining && index>=0) {
      const tabs = [...destination.tabs]
      const at = placement==='join' ? tabs.length : tabs.indexOf(anchor) + Number(placement==='right')
      tabs.splice(at,0,id)
      groups[index] = {...destination,tabs,active:id}
    } else {
      const group = source?.tabs.length===1 ? source : stack([id])
      groups.splice(index<0 ? groups.length : index+Number(placement==='after'),0,group)
    }
    this.commitMove(sections,owner,zone,bottomEdge,id)
  }
  commitMove(sections,owner,zone,bottomEdge,id) {
    const groups = sections[zone]
    const patch = {sections,...zoneState(zone,true)}
    if (this.values.hiddenViews.includes(id)) patch.hiddenViews = this.values.hiddenViews.filter(k=>k!==id)
    if (owner && owner!==zone && !sections[owner].some(g=>g.tabs.some(tab=>this.shown.has(tab)))) Object.assign(patch,zoneState(owner,false))
    if (bottomEdge) patch.dock = 'bottom'
    if (zone === 'bottom' && (bottomEdge || this.values.dock === 'bottom')) {
      patch.height = Math.max(this.values.height,limits.viewMinHeight*groups.length)
    }
    this.update(patch)
  }
  get navigation() {
    return this.values.activity.filter(id => this.knownSet.has(id) && this.zone(id)==='main')
  }
  swap() {
    const {sections,hidden,aux} = this.values
    const next = {...sections,main:sections.aux,aux:sections.main}
    this.update({sections:next,hidden:!aux,aux:!hidden})
  }
  reorder(id, before) {
    if (id === before) return
    const activity = this.values.activity.filter(item => item !== id)
    const n = activity.indexOf(before)
    activity.splice(n < 0 ? activity.length : n,0,id)
    this.update({activity})
  }
  toggleActivity(id) {
    const {activity} = this.values
    const next = activity.includes(id) ? activity.filter(item => item !== id) : [...activity,id]
    this.update({activity:next})
  }
  // Disabled packages keep dormant slots, including user moves and saved layouts.
  suspendViews(ids) {
    this.known = this.known.filter(id=>!ids.has(id))
    this.knownSet = new Set(this.known)
    this.index()
    this.events.emit('layout',['sections','hiddenViews'])
    this.events.emit('context')
  }
  // Apply the same registration change to reset, saved and live layouts.
  changeViews(additions,removals) {
    if (!additions.length && !removals.size) return
    const added = additions.map(item=>({...item,container:item.container ?? newId('dock')}))
    this.known = [...this.known.filter(id => !removals.has(id)),...additions.map(v => v.id)]
    this.knownSet = new Set(this.known)
    const apply = state => {
      const sections = {...state.sections}, present = new Set()
      const keep = list => list.some(id=>removals.has(id)) ? list.filter(id=>!removals.has(id)) : list
      let activity = keep(state.activity)
      const listed = new Set(activity)
      const hiddenViews = keep(state.hiddenViews)
      const containers = new Map()
      const edit = zone => {
        if (sections[zone]===state.sections[zone]) sections[zone] = [...sections[zone]]
        return sections[zone]
      }
      for (const zone of zones) {
        const original = state.sections[zone]
        let kept = 0
        for (const group of original) {
          const tabs = keep(group.tabs)
          if (!tabs.length) continue
          const copied = tabs!==group.tabs
          if (copied || original[kept]!==group) edit(zone)[kept] = copied
            ? {...group,tabs,active:tabs.includes(group.active)?group.active:tabs[0]} : group
          for (const id of tabs) present.add(id)
          containers.set(group.id,{zone,index:kept++,copied})
        }
        if (kept!==original.length) edit(zone).length = kept
      }
      for (const {id,zone,container} of added) {
        // A late registration binds to its existing slot without changing user choices.
        if (present.has(id)) {
          if (state===this.values) edit(this.zone(id))
          continue
        }
        const existing = containers.get(container)
        if (existing) {
          const list = edit(existing.zone)
          const index = existing.index
          if (!existing.copied) {
            list[index] = {...list[index],tabs:[...list[index].tabs]}
            existing.copied = true
          }
          list[index].tabs.push(id)
        } else {
          const group = stack([id],id,container)
          const index = edit(zone).push(group)-1
          containers.set(group.id,{zone,index,copied:true})
        }
        if (!listed.has(id)) {
          if (activity===state.activity) activity = [...activity]
          activity.push(id)
          listed.add(id)
        }
      }
      const next = {...state,sections,activity,hiddenViews}
      for (const zone of zones) if (state.sections[zone].length && !sections[zone].length)
        Object.assign(next,zoneState(zone,false))
      return next
    }
    this.defaults = apply(this.defaults)
    if (this.saved) this.saved = apply(this.saved)
    const next = apply(this.values)
    this.update(Object.fromEntries(Object.entries(next).filter(([key,value])=>value!==this.values[key])))
  }
  reset() { this.update({...this.defaults}) }
  dimension(key,size,available) {
    const min = {side:limits.minSide,auxWidth:limits.auxMin,height:limits.minPanel,panelWidth:limits.minPanelWidth}[key]
    const ratio = {side:limits.maxSideRatio,auxWidth:limits.maxAuxRatio,height:limits.maxPanelRatio,panelWidth:limits.maxPanelWidthRatio}[key]
    return Math.round(clamp(size,min,Math.max(min,available*ratio)))
  }
}
