import {config} from '../resources.js'
import {h,button,icon,selectBox} from '../dom.js'
import {input} from './components.js'

const levels = ['info','warn','error']
const channels = ['system','settings']

class LogView {
  el = h('section','log-view side-view')
  list = h('div','messages')
  level = 'all'
  source = 'all'
  query = ''
  constructor(app,tab) {
    this.app = app
    this.tab = tab
    this.list.role = 'log'
    if (tab==='notifications') {
      this.reader = new IntersectionObserver(entries=>{
        if (document.hidden || !this.visible || !app.layout.visible(tab)) return
        let changed = false
        for (const {target,isIntersecting,intersectionRect} of entries) {
          if (!isIntersecting || !intersectionRect.height || !this.list.contains(target)) continue
          this.reader.unobserve(target)
          if (!target.row.unread) continue
          target.row.unread = false
          changed = true
        }
        if (changed) app.events.emit('readNotices')
      })
      app.scope.own(()=>this.reader.disconnect())
      app.scope.listen(document,'visibilitychange',()=>{
        this.reader.disconnect()
        if (!document.hidden && this.visible)
          for (const el of this.list.children) if (el.row?.unread) this.reader.observe(el)
      })
    }
  }
  get limit() { return this.tab === 'notifications' ? config.limits.notificationRows : config.limits.logRows }
  focus() { this.el.querySelector('input')?.focus() }
  suspend() {
    this.visible = false
    this.reader?.disconnect()
  }
  append(row) {
    if (!this.visible || !this.matches(row)) return
    this.list.querySelector('.empty')?.remove()
    const atEnd = this.list.scrollHeight-this.list.scrollTop <= this.list.clientHeight+1
    this.list.append(this.entry(row))
    if (this.list.childElementCount > this.limit) this.remove(this.list.firstElementChild)
    if (atEnd) this.list.scrollTop = this.list.scrollHeight
  }
  remove(el) {
    this.reader?.unobserve(el)
    el.remove()
  }
  matches(row) {
    return (this.tab === 'notifications' ? row.notify : !row.cleared)
      && (this.level === 'all' || row.level === this.level)
      && (this.source === 'all' || row.source === this.source)
      && this.app.notices.text(row).toLowerCase().includes(this.query.toLowerCase())
  }
  entry(row) {
    const {t,prefs} = this.app
    const el = h('div','log-line '+row.level,
      h('time','',new Date(row.time).toLocaleTimeString(prefs.values.lang)),
      h('span','origin',t(row.source)),icon(row.level === 'info' ? 'info' : 'warn'),
      h('span','message-text',this.app.notices.text(row)))
    if (this.reader) {
      el.row = row
      if (row.unread && this.visible && !document.hidden) this.reader.observe(el)
    }
    return el
  }
  clear() {
    const {notices} = this.app
    for (const row of notices.rows) if (this.matches(row)) row.cleared = true
    notices.rows = notices.rows.filter(r => !r.cleared || r.notify)
    this.refresh()
  }
  refresh() {
    const {notices,t} = this.app
    this.reader?.disconnect()
    this.list.replaceChildren(...notices.rows.filter(r => this.matches(r)).slice(-this.limit).map(r => this.entry(r)))
    if (!this.list.childElementCount) this.list.append(h('div','empty',t('noMessages')))
    this.list.scrollTop = this.list.scrollHeight
  }
  mount() {
    const {t} = this.app
    this.visible = true
    const select = (items,key,title) => {
      const choices = [['all',t(title)],...items.map(id => [id,t(id)])]
      const select = selectBox(choices,this[key],val => { this[key] = val; this.refresh() })
      select.ariaLabel = t(title)
      return select
    }
    const filter = input(t('filter'),'search')
    filter.value = this.query
    filter.oninput = () => {this.query = filter.value; this.refresh()}
    const filters = h('div','filters',select(levels,'level','allLevels'),select(channels,'source','allChannels'),filter)
    this.el.replaceChildren(filters,this.list)
    this.refresh()
  }
}

export class Panel {
  el = h('section','panel')

  constructor(app,docks) {
    this.app = app
    this.docks = docks
    this.el.dataset.zone = 'bottom'
    const {scope,events} = app
    this.logs = ['output','notifications'].map(id => docks.views[id] = new LogView(app,id))
    this.toast = h('div','toast')
    this.toast.role = 'status'
    this.toast.hidden = true
    document.body.append(this.toast)
    scope.own(() => {clearTimeout(this.timer); this.toast.remove()})
    const count = () => events.emit('unread',app.notices.rows.filter(r=>r.unread).length)
    scope.own(events.on('readNotices',count))
    scope.own(events.on('preference',key=>{
      if (key==='lang' && this.last && !this.toast.hidden) this.show(this.last)
    }))
    scope.own(events.on('log',row => {
      if (row.notify) {
        const records = app.notices.rows.filter(r=>r.notify)
        if (records.length>config.limits.notificationRows) {
          records[0].notify = records[0].unread = false
          const log = docks.views.notifications
          if (log.visible && log.list.firstElementChild?.row===records[0]) log.remove(log.list.firstElementChild)
        }
        this.show(row)
      }
      if (row.notify) count()
      for (const log of this.logs) log.append(row)
    }))
  }
  clear() {
    this.docks.views.output.clear()
    if (this.docks.views.notifications.visible) this.docks.views.notifications.refresh()
  }
  show(row) {
    const {t,commands} = this.app
    this.toast.className = 'toast '+row.level
    const close = () => { this.toast.hidden = true }
    this.last = row
    const message = h('div','notice-body',this.app.notices.text(row))
    if (row.message.key==='settingsConflict') message.append(commands.button('reloadSettings',true))
    this.toast.replaceChildren(icon(row.level === 'info' ? 'info' : 'warn'),message,button('close',t('close'),close))
    this.toast.hidden = false
    clearTimeout(this.timer)
    this.timer = setTimeout(close,config.timing.toast)
  }
}
