import {config, languages, settings as schema} from '../resources.js'
import {request, Failure} from '../protocol.js'

export const validContributionId = id => typeof id==='string' && /^[a-z][\w-]*(\.[\w-]+)+$/i.test(id)

export const clamp = (n, min, max) => Math.min(max, Math.max(min, n))

function safely(fn,data) {
  try { fn(data) } catch (error) { console.error(error) }
}

export class Scope {
  #cleanup = []
  own(dispose) {
    this.#cleanup.push(dispose)
    return dispose
  }
  listen(target, event, handler, options) {
    target.addEventListener(event, handler, options)
    return this.own(() => target.removeEventListener(event, handler, options))
  }
  dispose() {
    for (const dispose of this.#cleanup.splice(0).reverse()) safely(dispose)
  }
}

export class Events {
  #topics = new Map()
  on(name, fn) {
    const listeners = this.#topics.get(name) ?? new Set()
    this.#topics.set(name, listeners)
    listeners.add(fn)
    return () => {
      listeners.delete(fn)
      if (listeners.size === 0) this.#topics.delete(name)
    }
  }
  emit(name, data) {
    for (const handler of [...(this.#topics.get(name) ?? [])]) safely(handler,data)
  }
}

export class Context {
  constructor(events) {
    this.events = events
    this.focus = 'page'
    this.closing = false
    this.disposing = false
    this.busy = new Set()
  }
  update(patch) {
    if (Object.keys(patch).every(key => this[key] === patch[key])) return
    Object.assign(this, patch)
    this.events.emit('context')
  }
}

export class Notices {
  rows = []
  constructor(events, t) {
    this.events = events
    this.t = t
  }
  log(source, message, level = 'info', notify = false) {
    const row = {source, message, level, time:Date.now(), notify, unread:notify}
    this.rows.push(row)
    if (this.rows.length > config.limits.logRows) {
      const index = this.rows.findIndex(row=>!row.notify)
      if (index!==-1) this.rows.splice(index,1)
    }
    this.events.emit('log',row)
  }
  text(row) {
    const msg = row.message
    return typeof msg === 'string' ? msg : [this.t(msg.key,msg.args),msg.detail].filter(Boolean).join('\n')
  }
  info = (key,args) => this.log('system',{key,args},'info',true)
  report = (error,source='system') => {
    if (error?.code === 'cancelled') return
    const message = typeof error?.code === 'string' ? {key:error.code,detail:error.detail} : error?.message || String(error)
    this.log(source,message,'error',true)
  }
  guard = fn => (...args) => Promise.resolve().then(() => fn(...args)).catch(this.report)
}

// Coalesce consecutive changes. A failed write remains pending and can be retried
// at the next change or during a deliberate shutdown.
export class DeferredWrite {
  #timer
  #queued = false
  #running
  constructor(delay,write,report,status=()=>{}) {
    Object.assign(this,{delay,write,report,status})
  }
  schedule() {
    this.#queued = true
    this.status('pending')
    clearTimeout(this.#timer)
    if (!this.paused) this.#timer = setTimeout(() => this.flush().catch(this.report),this.delay)
  }
  cancel() {
    this.#queued = false
    clearTimeout(this.#timer)
  }
  async pause() {
    this.paused = true
    clearTimeout(this.#timer)
    await this.#running?.catch(()=>{})
  }
  resume(discard) {
    this.paused = false
    if (discard) {this.cancel();this.status('ready')}
    else if (this.#queued) this.schedule()
  }
  get pending() {return this.#queued || !!this.#running || this.paused}
  async flush() {
    clearTimeout(this.#timer)
    if (this.paused) throw new Failure('stateBusy')
    while (this.#running) await this.#running
    if (!this.#queued) return
    this.#queued = false
    this.#running = Promise.resolve().then(this.write)
    try {
      await this.#running
      if (!this.#queued) this.status('ready')
    } catch (error) {
      this.#queued = true
      this.status('saveFailed')
      throw error
    } finally {
      this.#running = undefined
    }
  }
}

export function valid(def, value) {
  if (def.kind === 'boolean') return typeof value === 'boolean'
  if (def.kind === 'integer') return Number.isInteger(value) && value >= def.min && value <= def.max
  return def.values.includes(value)
}

export class Preferences {
  contributed = new Map()
  values = {}
  bindings = {}
  titles = new Map()
  constructor(events, initial, epoch=0) {
    this.epoch = epoch
    this.events = events
    this.defaults = Object.fromEntries(Object.entries(schema).map(([key, def]) => [key, def.default]))
    this.defaults.lang = config.locales.find(id => id.split('-')[0] === navigator.language.split('-')[0]) || config.fallback
    this.read(initial)
  }
  attach(notices) {
    this.notices = notices
    this.writer = new DeferredWrite(config.timing.persist,
      async () => {
        await request('configure', {epoch:this.epoch,settings:this.values,bindings:this.bindings})
        this.events.emit('preferencesCommitted')
      }, e => notices.report(e,'settings'),
      state => this.events.emit('writeState',{source:'settings',state}))
  }
  read(record, fallback = {}) {
    const settings = record?.settings ?? fallback
    this.values = {...this.defaults}
    // Keep dormant owners' preferences across unrelated edits by this window.
    for (const [key,value] of Object.entries(settings))
      if (validContributionId(key)) this.values[key] = value
    for (const [id, def] of Object.entries(schema)) {
      if (valid(def, settings?.[id])) this.values[id] = settings[id]
    }
    this.bindings = record?.bindings && typeof record.bindings === 'object' ? {...record.bindings} : {}
  }
  t = (key, args = {}) => {
    const title = this.titles.get(key)
    if (title) return title[this.values.lang] || title[config.fallback]
    const dict = languages[this.values.lang]
    const form = args.count === 1 && Object.hasOwn(dict,key + 'One') ? key + 'One' : key
    const value = Object.hasOwn(dict, form) ? dict[form] : key
    return value.replace(/\{(\w+)\}/g, (raw, id) => args[id] ?? raw)
  }
  get(id) {
    const def = this.contributed.get(id)
    return def && !valid(def,this.values[id]) ? def.default : this.values[id]
  }
  set(id, value) {
    if (this.reloading) throw new Failure('stateBusy')
    const def = this.contributed.get(id) || (Object.hasOwn(schema,id) && schema[id])
    if (!def || !valid(def, value)) throw new Failure('invalid')
    if (this.values[id] === value) return
    this.values[id] = value
    this.writer.schedule()
    this.events.emit('preference', id)
  }
  setBindings(value) {
    if (this.reloading) throw new Failure('stateBusy')
    this.bindings = value
    this.writer.schedule()
    this.events.emit('bindings')
  }
  reset() {
    for (const [key, value] of Object.entries(this.defaults)) this.set(key, value)
    for (const [id,def] of this.contributed) this.set(id,def.default)
  }
  async reload() {
    if (this.reloading) return
    this.reloading = true
    let loaded = false
    try {
      await this.writer.pause()
      const {settings,warnings,epoch} = await request('settings')
      this.epoch = epoch
      const previous = this.values
      this.read(settings)
      loaded = true
      for (const key of [...Object.keys(schema),...this.contributed.keys()]) {
        if (previous[key] !== this.values[key]) this.events.emit('preference',key)
      }
      this.events.emit('bindings')
      for (const error of warnings) this.notices.report(error)
    } finally {
      this.reloading = false
      this.writer.resume(loaded)
    }
  }
}
