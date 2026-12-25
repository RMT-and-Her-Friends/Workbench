import {commands, platform, config} from '../resources.js'
import {button} from '../dom.js'
import {Failure} from '../protocol.js'

const primary = config.platforms[platform] || 'Ctrl'
const modifiers = new Set(['Meta', 'Control', 'Alt', 'Shift', 'AltGraph', 'Process', 'Dead', 'Unidentified'])
export function chord(event) {
  if (modifiers.has(event.key) || event.isComposing || event.getModifierState('AltGraph')) return ''
  const value = event.key === ' ' ? 'Space' : event.code === 'Backslash' ? '\\'
    : event.key.length === 1 ? event.key.toUpperCase() : event.key
  return [(primary === 'Meta' ? event.metaKey : event.ctrlKey) && 'Ctrl',
    (primary === 'Meta' ? event.ctrlKey : event.metaKey) && 'Meta',
    event.altKey && 'Alt', event.shiftKey && 'Shift', value].filter(Boolean).join('+')
}

export const displayKey = key => primary === 'Meta'
  ? key.replace(/Ctrl|Meta|Alt/g, part => ({Ctrl: '⌘', Meta: '⌃', Alt: '⌥'})[part])
  : key

export class Commands {
  catalog = {...commands}
  #handlers = new Map()
  #keys = new Map()
  #dirty = new Set()
  constructor({prefs, events, notices, context, scope}) {
    this.prefs = prefs
    this.events = events
    this.notices = notices
    this.context = context
    this.t = prefs.t
    this.reindex()
    scope.own(() => {
      cancelAnimationFrame(this.frame)
      this.#handlers.clear()
      this.#keys.clear()
    })
    scope.own(events.on('catalog', () => {
      this.reindex()
      this.refresh()
    }))
    scope.own(events.on('bindings', () => {
      this.reindex()
      this.refresh()
    }))
    scope.own(events.on('context', () => this.refresh()))
    scope.own(events.on('preference', key => {
      if (key === 'lang') this.refresh()
    }))
    scope.listen(window, 'keydown', this.keydown)
  }
  register(id, run, when = () => true) {
    if (!Object.hasOwn(this.catalog, id) || this.#handlers.has(id)) throw new Failure('invalid', id)
    const handler = {run,when,controller:new AbortController()}
    this.#handlers.set(id, handler)
    return () => {
      if (this.#handlers.get(id) !== handler) return
      this.#handlers.delete(id)
      this.context.busy.delete(handler)
      handler.controller.abort()
    }
  }
  binding(id) {
    if (this.catalog[id]?.hidden) return ''
    const key = this.prefs.bindings[id]
    return typeof key === 'string' ? key : this.catalog[id].key
  }
  key(id) {
    const key = this.binding(id)
    return this.owner(id,key)===id ? key : ''
  }
  owner(id,key) {
    return this.#keys.get(key)?.get(this.catalog[id].keyScope)
  }
  reindex() {
    const previous = this.#keys
    const conflicts = new Set()
    this.#keys = new Map()
    for (const id of Object.keys(this.catalog)) {
      const key = this.binding(id)
      if (!key) continue
      const scope = this.catalog[id].keyScope
      if (!this.#keys.has(key)) this.#keys.set(key,new Map())
      const owner = this.owner(id,key)
      if (owner) {
        conflicts.add(id)
        if (previous.get(key)?.get(scope)!==owner || !this.conflicts?.has(id))
          this.notices.report(new Failure('keyConflict', displayKey(key)+' · '+this.t(owner)+' / '+this.t(id)), 'settings')
        continue
      }
      this.#keys.get(key).set(scope,id)
    }
    this.conflicts = conflicts
  }
  setKey(id, key) {
    const owner = this.owner(id,key)
    if (owner && owner !== id) throw new Failure('keyConflict', displayKey(key) + ' · ' + this.t(owner))
    const next = {...this.prefs.bindings}
    if (key === this.catalog[id].key) delete next[id]
    else next[id] = key
    this.prefs.setBindings(next)
  }
  can(id, args) {
    return !this.context.closing && !this.context.busy.has(this.#handlers.get(id))
      && !!this.#handlers.get(id)?.when(args, this.context)
  }
  async execute(id, args) {
    if (!this.can(id, args)) return
    const handler = this.#handlers.get(id)
    const {signal} = handler.controller
    try {
      const task = handler.run(args,{signal})
      if (!task || typeof task.then !== 'function') return task
      if (signal.aborted) {Promise.resolve(task).catch(()=>{});return}
      this.context.busy.add(handler)
      this.refresh(id)
      let cancel
      try {
        const revoked = new Promise(resolve => {
          cancel = () => resolve(undefined)
          signal.addEventListener('abort',cancel,{once:true})
        })
        return await Promise.race([task,revoked])
      } finally {
        signal.removeEventListener('abort',cancel)
      }
    } catch (error) {
      if (!signal.aborted) this.notices.report(error)
    } finally {
      if (this.context.busy.delete(handler)) this.refresh(id)
    }
  }
  items(ids, args) {
    const list = ids ?? Object.keys(this.catalog).filter(id => !this.catalog[id].hidden)
    return list.filter(id => id==='-' || this.can(id,args)).map(id => {
      if (id==='-') return null
      const handler = this.#handlers.get(id)
      return {id,label:this.t(id),glyph:this.catalog[id].glyph,detail:displayKey(this.key(id)),search:id,
        run:() => { if (handler===this.#handlers.get(id)) return this.execute(id,args) }}
    })
  }
  button(id, text = false, cls = '', args) {
    const el = button(this.catalog[id].glyph, this.t(id), () => this.execute(id,args), cls, text)
    el.commandArgs = args
    el.dataset.command = id
    this.update(el)
    return el
  }
  update(el) {
    const id = el.dataset.command
    if (!Object.hasOwn(this.catalog,id)) return
    const name = this.t(id)
    const scope = this.catalog[id].keyScope
    const title = [name, displayKey(this.key(id)),scope && this.t(scope)].filter(Boolean).join('  ')
    if (el.title !== title) el.title = title
    if (el.ariaLabel !== name) el.ariaLabel = name
    const disabled = !this.can(id,el.commandArgs)
    if (el.disabled !== disabled) el.disabled = disabled
    const label = el.querySelector('.caption')
    if (label && label.textContent !== name) label.textContent = name
  }
  refresh(id) {
    if (id) this.#dirty.add(id)
    else this.fullRefresh = true
    if (this.frame) return
    this.frame = requestAnimationFrame(() => {
      this.frame = null
      const selector = this.fullRefresh ? '[data-command]' :
        [...this.#dirty].map(key=>'[data-command="'+CSS.escape(key)+'"]').join(',')
      this.#dirty.clear()
      this.fullRefresh = false
      document.querySelectorAll(selector).forEach(el => this.update(el))
    })
  }
  keydown = event => {
    if (event.defaultPrevented || event.isComposing || event.key==='Escape') return
    const key = chord(event)
    if (config.keys.reserved.includes(key)) event.preventDefault()
    if (document.querySelector('dialog[open]')) return
    const bindings = this.#keys.get(key)
    if (!bindings) return
    const zone = event.target.closest?.('[data-zone]')?.dataset.zone ||
      (event.target.closest?.('.page-group') ? 'page' : undefined)
    const id = bindings.get(zone) || bindings.get(undefined)
    if (!id) return
    const editing = event.target.matches?.('input,select,textarea,[contenteditable=true]')
    if (editing && !config.keys.forms.includes(id)) return
    event.preventDefault()
    if (!event.repeat || ['nextTab','prevTab','nextGroup','prevGroup'].includes(id)) this.execute(id)
  }
}
