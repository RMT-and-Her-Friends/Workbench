import {config,menus} from '../resources.js'
import {h,button,icon} from '../dom.js'
import {clamp} from '../core/services.js'
import {drag,grip,spacer,tabKeys} from './components.js'
import {preferences,keyboardShortcuts} from './preferences.js'

function welcome({t,commands,layout}) {
  const actions = h('section','start-list',h('h3','',t('start')))
  const keys = new Map()
  for (const id of menus.home) {
    const row = commands.button(id,true,'row')
    const key = h('kbd')
    keys.set(id,key)
    row.append(spacer(),key)
    actions.append(row)
  }
  const views = h('section','start-list',h('h3','',t('view')))
  const rows = new Map()
  const el = h('section','welcome',h('div','welcome-content',
    h('header','line',icon('logo'),h('h1','',config.name+' '+t('workbench'))),
    h('div','welcome-columns',actions,views)))
  el.syncKeys = () => {
    for (const [id,key] of keys) {
      const label = commands.items([id])[0]?.detail || ''
      if (key.textContent!==label) key.textContent = label
      key.hidden = !label
    }
  }
  el.syncViews = () => {
    const present = layout.knownSet
    for (const [id,row] of rows) if (!present.has(id)) {
      row.remove()
      rows.delete(id)
    }
    for (const id of layout.known) {
      if (!rows.has(id)) {
        const row = commands.button(id,true,'row')
        row.append(spacer(),h('small','muted'))
        rows.set(id,row)
        views.append(row)
      }
      const label = rows.get(id).lastChild
      const area = t(layout.zone(id))
      if (label.textContent!==area) label.textContent = area
    }
  }
  el.syncKeys()
  el.syncViews()
  return el
}

export const pageTypes = new Map([['welcome',welcome],['settings',preferences],['shortcuts',keyboardShortcuts]])

class GroupView {
  el = h('section','page-group')
  body = h('div','group-body')
  strip = h('div','tabs')
  tabs = new Map()
  constructor(owner,group) {
    this.owner = owner
    this.app = owner.app
    this.group = group
    const {groups} = this.app
    this.el.dataset.group = group.id
    this.body.tabIndex = -1
    this.body.id = group.id+'-body'
    this.strip.role = 'tablist'
    this.strip.onkeydown = tabKeys
    this.body.role = 'tabpanel'
    this.el.addEventListener('focusin',e => {
      if (this.body.contains(e.target) && e.target!==this.body) this.lastFocus = e.target
    })
    this.el.onfocusin = this.el.onpointerdown = () => groups.activate(group,group.active,false)
    this.strip.onwheel = e => {
      if (!e.deltaY || this.strip.scrollWidth <= this.strip.clientWidth) return
      e.preventDefault()
      this.strip.scrollLeft += e.deltaY
    }
    this.toolbar = h('header','toolbar',this.strip)
    this.el.append(this.toolbar,this.body)
    this.controls()
    this.observer = new ResizeObserver(() => {this.fit();this.app.commands.refresh('splitRight')})
    this.observer.observe(this.strip)
  }
  controls() {
    const {commands,menu,t,groups} = this.app
    this.overflow = button('down',t('page'),e => menu.show(e.currentTarget,groups.tabs(this.group).map(({id}) => ({
      label:t(id),glyph:id===groups.activeId(this.group)?'check':commands.catalog[id].glyph,run:() => groups.activate(this.group,id)
    }))))
    this.overflow.hidden = true
    const more = button('more',t('page'),e => menu.show(e.currentTarget,commands.items(menus.page)))
    this.strip.ariaLabel = t('page')
    this.toolbar.replaceChildren(this.strip,h('div','group-actions',this.overflow,commands.button('splitRight',false,'',this.group),more))
  }
  fit() {
    const {strip,overflow} = this
    overflow.hidden = strip.scrollWidth <= strip.clientWidth + overflow.offsetWidth
    const tab = strip.querySelector('.selected')
    if (!tab) return
    if (tab.offsetLeft < strip.scrollLeft) strip.scrollLeft = tab.offsetLeft
    else if (tab.offsetLeft+tab.offsetWidth > strip.scrollLeft+strip.clientWidth)
      strip.scrollLeft = tab.offsetLeft+tab.offsetWidth-strip.clientWidth
  }
  tab(view) {
    const {group,app:{t,groups,commands,menu}} = this
    const {id,pinned} = view
    const activate = () => groups.activate(group,id)
    const close = button(pinned?'pin':'close',t(pinned?'unpin':'close'),() => {
      if (pinned) {activate();groups.pin()}
      else this.app.notices.guard(()=>this.app.packages.closeTabs([{group,id}]))()
    },'tab-close')
    close.dataset.noDrag = ''
    const name = button(commands.catalog[id].glyph,t(id),activate,'tab-name',true)
    name.role = 'tab'
    name.id = group.id+'-'+id
    name.setAttribute('aria-controls',this.body.id)
    const el = h('div','tab',name,close)
    el.role = 'presentation'
    el.classList.toggle('pinned',pinned)
    el.dataset.tab = id
    el.oncontextmenu = e => {
      e.preventDefault()
      groups.activate(group,id,false)
      menu.show(e,commands.items(menus.tab))
    }
    el.onauxclick = e => { if (e.button === 1 && !pinned) this.app.notices.guard(()=>this.app.packages.closeTabs([{group,id}]))() }
    name.ondblclick = () => groups.pin()
    this.owner.tabDrag(el,group,view)
    return el
  }
  tabStrip(reset=false) {
    const {groups,t} = this.app
    const items = groups.tabs(this.group)
    if (reset) {this.strip.replaceChildren();this.tabs.clear()}
    const present = new Set(items)
    for (const [item,node] of this.tabs) if (!present.has(item) || item.pinned!==node.classList.contains('pinned')) {
      node.remove()
      this.tabs.delete(item)
    }
    if (!items.length) {
      this.strip.replaceChildren(h('span','welcome-name',t('workbench')))
      return
    }
    this.strip.querySelector('.welcome-name')?.remove()
    items.forEach((item,i) => {
      if (!this.tabs.has(item)) this.tabs.set(item,this.tab(item))
      const node = this.tabs.get(item)
      if (this.strip.children[i]!==node) this.strip.insertBefore(node,this.strip.children[i]||null)
    })
  }
  display(force=false) {
    const {groups,layout} = this.app
    const active = groups.activeId(this.group)
    for (const [tab,el] of this.tabs) {
      const selected = tab.id===active
      el.classList.toggle('selected',selected)
      el.firstChild.setAttribute('aria-selected',selected)
      el.firstChild.tabIndex = selected?0:-1
    }
    if (active) this.body.setAttribute('aria-labelledby',this.group.id+'-'+active)
    else this.body.removeAttribute('aria-labelledby')
    this.fit()
    const suspended = layout.zen && this.group!==groups.current
    if (suspended) {
      this.shown = undefined
      this.body.firstChild?.dispose?.()
      this.body.replaceChildren()
      this.lastFocus = null
      return
    }
    if (this.shown===active && !force) return
    const previous = this.body.contains(document.activeElement) ? document.activeElement : null
    const index = previous ? this.focusables().indexOf(previous) : -1
    const scroll = this.body.scrollTop
    this.lastFocus = null
    this.shown = active
    this.body.firstChild?.dispose?.()
    const tab = this.group.tabs.find(item=>item.id===active)
    this.body.replaceChildren((this.app.pageTypes.get(active) || welcome)(this.app,tab))
    if (force) {
      this.body.scrollTop = scroll
      if (previous) (this.focusables()[index] || this.body).focus({preventScroll:true})
    }
  }
  focusables() {
    return [...this.body.querySelectorAll('input:enabled,select:enabled,textarea:enabled,button:enabled,[tabindex="0"]')]
      .filter(el=>el.getClientRects().length)
  }
  focus() {
    const last = this.lastFocus
    const target = last?.isConnected && !last.disabled && last.getClientRects().length ? last : this.focusables()[0]
    const focus = target || this.body
    focus.focus()
  }
  dispose() { this.observer.disconnect();this.body.firstChild?.dispose?.() }
}

export class Pages {
  el = h('div','pages')
  groups = new Map()
  splits = new WeakMap()
  constructor(app) {
    this.app = app
    const on = (topic,fn) => app.scope.own(app.events.on(topic,fn))
    app.groups.room = (group,axis) => {
      const el = this.groups.get(group)?.el
      if (!el || !el.isConnected || app.layout.zen) return false
      const horizontal = axis==='x'
      const extent = horizontal?el.clientWidth:el.clientHeight
      const min = horizontal?config.limits.pageMinWidth:config.limits.pageMinHeight
      return extent >= 2*min + config.limits.dividerWidth
    }
    on('groups',() => this.layout())
    on('tabs',group => {
      const pane = this.groups.get(group)
      pane.tabStrip()
      pane.display()
    })
    on('active',group => {
      this.highlight()
      if (app.layout.zen) for (const pane of this.groups.values()) pane.display()
      else this.groups.get(group)?.display()
    })
    on('focusPage',group => this.groups.get(group)?.focus())
    on('preference',key => {
      if (key==='lang') for (const grip of this.el.querySelectorAll('.grip')) grip.ariaLabel=app.t('resizePages')
      for (const pane of this.groups.values()) {
        if (key === 'lang') {pane.controls();pane.tabStrip(true)}
        if (key === 'lang') pane.display(true)
        else if (pane.shown==='settings') {
          if (app.prefs.contributed.has(key)) pane.body.firstChild.syncContributions()
          else pane.body.firstChild.refresh()
        }
      }
    })
    on('settingsSchema',()=>{
      for (const pane of this.groups.values()) if (pane.shown==='settings') pane.body.firstChild.syncContributions()
    })
    on('sideSize',() => {
      for (const pane of this.groups.values()) pane.body.firstChild?.syncWidth?.()
    })
    on('tray',() => {
      for (const pane of this.groups.values()) if (pane.shown==='settings') pane.body.firstChild.refresh()
    })
    const refreshCatalog = () => {
      for (const pane of this.groups.values()) {
        if (pane.shown === 'shortcuts') pane.body.firstChild.refresh()
        else pane.body.firstChild?.syncKeys?.()
      }
    }
    on('bindings',refreshCatalog)
    on('catalog',refreshCatalog)
    on('layout',keys => {
      for (const pane of this.groups.values()) {
        if (keys.includes('zen')) pane.display()
        if (keys.includes('sections')) pane.body.firstChild?.syncViews?.()
        if (pane.shown === 'settings') pane.body.firstChild.refresh()
      }
    })
    app.scope.own(() => {for (const pane of this.groups.values()) pane.dispose()})
    this.layout()
  }
  get current() { return this.groups.get(this.app.groups.current) }
  highlight() {
    for (const pane of this.groups.values()) pane.el.classList.toggle('current',pane === this.current)
  }
  layout() {
    const {groups,events,t} = this.app
    const active = new Set(groups.all)
    for (const [group,pane] of this.groups) if (!active.has(group)) {
      pane.dispose()
      this.groups.delete(group)
    }
    const build = node => {
      if (!node.axis) {
        if (!this.groups.has(node)) this.groups.set(node,new GroupView(this,node))
        const pane = this.groups.get(node)
        pane.tabStrip()
        pane.display()
        return pane.el
      }
      const x = node.axis === 'x'
      const first = build(node.first), second = build(node.second)
      const cached = this.splits.get(node)
      if (cached?.firstChild===first && cached.lastChild===second && cached.childElementCount===3) return cached
      const container = h('div','split '+node.axis)
      this.splits.set(node,container)
      const extent = () => x ? container.clientWidth : container.clientHeight
      let preview
      const draw = ratio => {
        first.style.flex = ratio + ' 1 0'
        second.style.flex = (1-ratio) + ' 1 0'
      }
      const apply = ratio => {
        const min = x ? config.limits.pageMinWidth : config.limits.pageMinHeight
        const bound = container.isConnected ? Math.min(.5,min/Math.max(1,extent())) : 0
        preview = clamp(ratio,Math.max(config.split.min,bound),Math.min(config.split.max,1-bound))
        draw(preview)
      }
      const divider = grip(node.axis,() => node.ratio*extent(),size => apply(size/Math.max(1,extent())),
        () => {node.ratio=preview;events.emit('session')},t('resizePages'),() => apply(config.split.initial),
        () => draw(node.ratio))
      container.append(first,divider,second)
      draw(node.ratio)
      return container
    }
    const tree = build(groups.root)
    tree.style.flex = '1 1 0'
    if (this.el.firstChild!==tree) this.el.replaceChildren(tree)
    this.highlight()
  }
  tabDrag(el,from,view) {
    const {groups,notices} = this.app
    let target, before, marked, edge
    const clear = () => {
      marked?.classList.remove('drop-target','drop-after')
      if (marked) {delete marked.dataset.edge;delete marked.dataset.hint}
      edge = null
      marked = null
    }
    drag(el,event => {
      clear()
      const hover = document.elementFromPoint(event.clientX,event.clientY)
      const group = hover?.closest('[data-group]')
      target = group && this.app.groups.find(group.dataset.group)
      if (!target) return
      const tab = hover.closest('[data-tab]')
      const body = hover.closest('.group-body')
      if (body) {
        const bounds = body.getBoundingClientRect()
        const x = (event.clientX-bounds.left)/bounds.width, y = (event.clientY-bounds.top)/bounds.height
        const edges = {left:x,right:1-x,top:y,bottom:1-y}
        const side = Object.keys(edges).sort((a,b) => edges[a]-edges[b])[0]
        if (edges[side] < config.limits.dropEdgeRatio) {
          if (!groups.fits(target,['left','right'].includes(side)?'x':'y')) {
            target = null
            marked = body
            body.dataset.edge = 'blocked'
            body.dataset.hint = this.app.t(groups.canSplit?'splitSpace':'groupLimit')
            return
          }
          edge = side
          marked = body
          body.dataset.edge = edge
          return
        }
      }
      const rect = tab?.getBoundingClientRect()
      const after = rect && event.clientX > rect.left + rect.width/2
      before = (after ? tab.nextElementSibling : tab)?.dataset.tab
      marked = tab || group
      marked.classList.toggle('drop-after',!!after)
      marked.classList.add('drop-target')
    },(event,cancel) => {
      const side = edge, dest = target
      clear()
      target = null
      if (!dest || cancel) return
      const copy = event.ctrlKey || event.altKey || event.metaKey
      if (side) {
        const duplicate = copy || (dest === from && from.tabs.length === 1)
        notices.guard(() => groups.drop(from,view.id,dest,side,duplicate))()
      } else if (copy && dest !== from) groups.open(view.id,dest)
      else notices.guard(()=>groups.move(from,view.id,dest,before))()
    })
  }
}
