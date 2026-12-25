import {config} from '../resources.js'
import {clamp,validContributionId} from '../core/services.js'
import {Failure} from '../protocol.js'

export function newId(prefix) {
  const bytes = crypto.getRandomValues(new Uint8Array(config.limits.groupIdLength))
  return prefix + '-' + Array.from(bytes, b => b.toString(16).padStart(2,'0')).join('')
}
function tab(id, view = {}) {
  return {id,pinned:!!view.pinned,instance:view.instance || 'main',...(view.state && typeof view.state==='object' ? {state:structuredClone(view.state)} : {})}
}
function leaf() {
  return {id:newId('group'),tabs:[],active:null}
}
function leaves(node) {
  return node.axis ? [...leaves(node.first), ...leaves(node.second)] : [node]
}
function replace(node, target, next) {
  if (node === target) return next
  if (node.axis) {
    node.first = replace(node.first, target, next)
    node.second = replace(node.second, target, next)
    if (!node.first) return node.second
    if (!node.second) return node.first
  }
  return node
}

export class Groups {
  constructor(events, state, types) {
    this.events = events
    this.types = types
    this.load(state)
  }
  load(state) {
    const seen = new Set()
    const restore = (data, depth) => {
      if (!data || depth >= config.limits.maxGroups || seen.size >= config.limits.maxGroups) return null
      if (data.axis === 'x' || data.axis === 'y') {
        const first = restore(data.first, depth+1)
        const second = restore(data.second, depth+1)
        if (!first || !second) return first || second
        const ratio = clamp(Number(data.ratio) || config.split.initial, config.split.min, config.split.max)
        return {axis:data.axis, ratio, first, second}
      }
      if (!Array.isArray(data.tabs)) return null
      const group = leaf()
      if (typeof data.id === 'string' && /^group-[0-9a-f]+$/.test(data.id) && !seen.has(data.id)) group.id = data.id
      seen.add(group.id)
      const ids = new Set()
      for (const item of data.tabs) {
        if (!this.types.has(item?.id) && !validContributionId(item?.id) || ids.has(item.id)) continue
        ids.add(item.id)
        group.tabs.push(tab(item.id,item))
      }
      group.active = group.tabs.find(t => t.id === data.active)?.id ?? group.tabs[0]?.id ?? null
      return group
    }
    this.root = restore(state?.root,0) || leaf()
    const instances=new Set()
    for (const item of this.views) {
      if (!/^(main|tab-[0-9a-f]+)$/.test(item.instance) || instances.has(item.id+'#'+item.instance)) item.instance=newId('tab')
      instances.add(item.id+'#'+item.instance)
    }
    this.current = this.all.find(g => g.id === state?.current) || this.all[0]
  }
  get all() { return leaves(this.root) }
  get multiple() { return !!this.root.axis }
  tabs(group) { return group.tabs.filter(tab => this.types.has(tab.id)) }
  activeId(group) {
    return this.types.has(group.active) ? group.active : this.tabs(group)[0]?.id ?? null
  }
  get active() { return this.activeId(this.current) }
  fits(group,axis) { return this.canSplit && (!this.room || this.room(group,axis)) }
  restore(state) {
    this.load(state)
    this.changed(this.current,'groups')
  }
  get canSplit() { return this.all.length < config.limits.maxGroups }
  get views() { return this.all.flatMap(group => group.tabs) }
  find(id) { return this.all.find(g => g.id === id) }
  count(id) { return this.views.filter(v => v.id === id).length }
  serialize() {
    const shape = node => node.axis
      ? {axis:node.axis,ratio:node.ratio,first:shape(node.first),second:shape(node.second)}
      : {id:node.id,active:node.active,tabs:node.tabs.map(({id,pinned,instance,state})=>({id,pinned,instance,...(state && !state.owner?{state}:{})}))}
    return {root:shape(this.root),current:this.current.id}
  }
  fresh(id) {
    return this.views.some(t=>t.id===id && t.instance==='main') ? newId('tab') : 'main'
  }
  changed(group, type) {
    this.events.emit(type, group)
    this.events.emit('context')
    this.events.emit('session')
  }
  activate(group, id = group.active, focus = true) {
    if (!this.all.includes(group) || (id && !group.tabs.some(item => item.id === id))) return
    const previous = this.current
    const switched = group.active !== id
    group.active = id
    this.current = group
    if (switched || previous !== group) this.changed(group,'active')
    if (focus) this.events.emit('focusPage',group)
  }
  open(id, group = this.current, focus = true) {
    if (!this.all.includes(group)) group = this.current
    if (!group.tabs.some(item => item.id === id)) {
      group.tabs.push(tab(id,{instance:this.fresh(id)}))
      this.changed(group,'tabs')
    }
    this.activate(group,id,focus)
  }
  split(axis,current=this.current) {
    if (!this.fits(current,axis)) throw new Failure(this.canSplit?'splitSpace':'groupLimit')
    const next = leaf()
    const active = this.activeId(current)
    if (active) {
      next.active = active
      const copy=tab(active,current.tabs.find(v => v.id === active))
      copy.instance=newId('tab')
      next.tabs.push(copy)
    }
    this.root = replace(this.root,current,{axis,first:current,second:next,ratio:config.split.initial})
    this.current = next
    this.changed(next,'groups')
    this.events.emit('focusPage',next)
  }
  remove(group, id) {
    const index = group.tabs.findIndex(item => item.id === id)
    if (index < 0) return
    group.tabs.splice(index,1)
    if (group.active === id) group.active = (group.tabs[index] || group.tabs.at(-1))?.id ?? null
    if (!group.tabs.length && this.multiple) {
      const previous = this.all
      const n = previous.indexOf(group)
      this.root = replace(this.root,group,null)
      if (this.current === group) this.current = previous[n+1] || previous[n-1]
      this.changed(this.current,'groups')
    } else this.changed(group,'tabs')
  }
  removeMany(tabs) {
    if (!tabs.length) return
    if (tabs.length === 1) return this.remove(tabs[0].group,tabs[0].id)
    const byGroup = new Map()
    for (const {group,id} of tabs) {
      if (!byGroup.has(group)) byGroup.set(group,new Set())
      byGroup.get(group).add(id)
    }
    for (const [group,ids] of byGroup) {
      const index = group.tabs.findIndex(t => t.id === group.active)
      group.tabs = group.tabs.filter(t => !ids.has(t.id))
      if (ids.has(group.active)) group.active = (group.tabs[index] || group.tabs.at(-1))?.id ?? null
      if (!group.tabs.length && this.multiple) this.root = replace(this.root,group,null)
    }
    if (!this.all.includes(this.current)) this.current = this.all[0]
    this.changed(this.current,'groups')
  }
  closeEmpty(group) {
    if (group.tabs.length || !this.multiple) return
    this.root = replace(this.root,group,null)
    if (this.current === group) this.current = this.all[0]
    this.changed(this.current,'groups')
  }
  drop(from,id,target,edge,copy = false) {
    if (!this.all.includes(from) || !this.all.includes(target)) return
    const view = from.tabs.find(item => item.id === id)
    if (!view || (!copy && from === target && from.tabs.length === 1)) return
    const axis = edge === 'left' || edge === 'right' ? 'x' : 'y'
    if (!this.fits(target,axis)) throw new Failure(this.canSplit?'splitSpace':'groupLimit')
    const next = leaf()
    next.tabs.push(copy ? {...tab(id,view),instance:newId('tab')} : view)
    next.active = id
    if (!copy) {
      const at = from.tabs.indexOf(view)
      from.tabs.splice(at,1)
      if (from.active === id) from.active = (from.tabs[at] || from.tabs.at(-1))?.id ?? null
      if (!from.tabs.length) this.root = replace(this.root,from,null)
    }
    const leading = edge === 'left' || edge === 'top'
    this.root = replace(this.root,target,{axis,first:leading?next:target,second:leading?target:next,ratio:config.split.initial})
    this.current = next
    this.changed(next,'groups')
    this.events.emit('focusPage',next)
  }
  move(from, id, to, before) {
    if (!this.all.includes(from) || !this.all.includes(to)) return
    const item = from.tabs.find(t => t.id === id)
    if (!item || (from === to && before === id)) return
    if (from !== to && to.tabs.some(t => t.id === id)) throw new Failure('pageAlreadyOpen')

    if (from === to) from.tabs.splice(from.tabs.indexOf(item),1)
    const index = to.tabs.findIndex(t => t.id === before)
    to.tabs.splice(index < 0 ? to.tabs.length : index,0,item)
    to.tabs.sort((a,b) => Number(b.pinned)-Number(a.pinned))
    if (from !== to) this.remove(from,id)
    this.changed(to,'tabs')
    this.activate(to,id)
  }
  pin() {
    const group = this.current
    const item = group.tabs.find(t => t.id === this.active)
    if (!item) return

    item.pinned = !item.pinned
    group.tabs.sort((a,b) => Number(b.pinned)-Number(a.pinned))
    this.changed(group,'tabs')
  }
  merge(confirmed = false) {
    const tabs = this.views
    if (!confirmed && new Set(tabs.map(tab=>tab.id)).size !== tabs.length) return false
    const group = this.current
    const present = new Set(group.tabs.map(item=>item.id))
    for (const item of tabs) if (!present.has(item.id)) {
      group.tabs.push(item)
      present.add(item.id)
    }
    group.tabs.sort((a,b) => Number(b.pinned)-Number(a.pinned))
    group.active ??= group.tabs[0]?.id ?? null
    this.root = group
    this.changed(group,'groups')
    return true
  }
  cycle(delta, groups = false) {
    const list = groups ? this.all : this.tabs(this.current)
    if (!list.length) return
    const at = groups ? list.indexOf(this.current) : list.findIndex(item => item.id === this.active)
    const next = list[(at+delta+list.length)%list.length]
    if (groups) this.activate(next,this.activeId(next))
    else this.activate(this.current,next.id)
  }
}
