import {config,menus} from '../resources.js'
import {h,button} from '../dom.js'
import {Docks} from './docks.js'
import {displayKey} from '../core/commands.js'
import {grip,spacer} from './components.js'
import {WindowControls} from './window.js'
import {Panel} from './panel.js'

export class Workbench {
  root = document.getElementById('workbench')
  top = h('header','top')
  rail = h('nav','rail')
  aside = h('aside','sidebar')
  aux = h('aside','sidebar auxiliary')
  dock = h('div','dock')
  main = h('div','main')
  status = h('footer','statusbar')
  writes = new Map()
  unread = h('span','unread')
  constructor(app) {
    this.app = app
    const {events,scope,pages,layout} = app
    this.windowControls = new WindowControls(app,this.top)
    this.docks = new Docks(app)
    this.views = this.docks.views
    this.panel = new Panel(app,this.docks)
    this.media = matchMedia('(prefers-color-scheme: light)')
    this.sideGrip = this.divider('side')
    this.auxGrip = this.divider('auxWidth')
    this.dock.append(pages.el,this.panel.el)
    this.main.append(this.rail,this.aside,this.sideGrip,this.dock,this.auxGrip,this.aux)
    this.root.style.setProperty('--group-width',config.limits.pageMinWidth+'px')
    this.root.style.setProperty('--group-height',config.limits.pageMinHeight+'px')
    this.root.style.setProperty('--view-min-height',config.limits.viewMinHeight+'px')
    this.root.style.setProperty('--divider-width',config.limits.dividerWidth+'px')
    this.root.replaceChildren(this.top,this.main,this.status)
    const on = (id,fn) => scope.own(events.on(id,fn))
    on('layout',keys => this.arrange(keys))
    scope.listen(document,'pointerdown',e => {
      const s = layout.values
      if (s.aux && this.aux.classList.contains('floating') && !app.dialogs.open && !e.target.closest('.auxiliary,.aux-grip,.menu,.top-actions,.rail')) {
        layout.update({aux:false})
      }
    },true)
    scope.listen(window,'keydown',e => {
      if (e.key !== 'Escape' || e.defaultPrevented || e.isComposing || app.dialogs.open) return
      if (layout.zen) layout.focusMode(false)
      else if (layout.values.aux && this.aux.classList.contains('floating')) layout.update({aux:false})
      else app.commands.execute('focus')
    })
    on('writeState',({source,state}) => {
      this.writes.set(source,state)
      this.writeStatus()
    })
    on('unread',count => { this.unread.textContent = count || '' })
    on('bindings',() => this.header())
    on('preference',key => {
      if (key === 'lang') {this.localize();this.arrange(['locale'])}
      if (['theme','density'].includes(key)) this.paint()
      if (key === 'density') this.statusBar()
    })
    scope.listen(this.media,'change',() => this.paint())
    scope.listen(window,'resize',() => this.dimensions())
    scope.listen(this.main,'focusin',e => {
      if (e.target.closest('[data-zone]')) app.context.update({focus:e.target.closest('[data-id]')?.dataset.id || 'panel'})
      if (e.target.closest('.page-group')) app.context.update({focus:'page'})
    })
    this.localize()
    this.arrange(['dock','panel','hidden','sections','activity'])
    this.paint()
  }
  paint() {
    const {theme,density} = this.app.prefs.values
    document.documentElement.dataset.density = density
    this.root.dataset.theme = theme === 'system' ? (this.media.matches ? 'light' : 'dark') : theme
    this.app.events.emit('environment')
    this.header()
  }
  localize() {
    const {prefs,t} = this.app
    document.documentElement.lang = prefs.values.lang
    document.title = config.name+(this.app.capabilities.number>1?' #'+this.app.capabilities.number:'')
    this.windowControls.localize()
    this.rail.ariaLabel = t('activity')
    this.aside.ariaLabel = t('sidebar')
    this.sideGrip.ariaLabel = t('resizeSide')
    if (this.panelGrip) this.panelGrip.ariaLabel = t('resizePanel')
    this.header()
    this.activity()
    this.aux.ariaLabel = t('aux')
    this.auxGrip.ariaLabel = t('resizeAux')
    this.auxGrip.classList.add('aux-grip')
    this.statusBar()
  }
  header() {
    const {commands,t,menu,layout} = this.app
    const titles = config.topMenus
    const menuItems = id => {
      const base = id==='view' ? [...layout.known,...menus.view] : menus[id]
      const included = new Set(base)
      const extra = Object.keys(commands.catalog).filter(key=>!commands.catalog[key].hidden && commands.catalog[key].menu===id && !included.has(key))
      return commands.items(extra.length ? [...base,'-',...extra] : base)
    }
    const items = titles.map(id =>
      button(null,t(id),e => menu.show(e.currentTarget,menuItems(id)),'menu-title',true))
    const brand = button('logo',document.title,e => {
      const anchor = e.currentTarget
      menu.show(anchor,titles.map(id => ({
        label:t(id),glyph:'right',run:() => menu.show(anchor,menuItems(id))
      })))
    },'brand-menu',true)
    brand.title = t('menu')
    const middle = button('search',t('commandCenter'),() => commands.execute('palette'),'command-center',true)
    const key = displayKey(commands.key('palette'))
    if (key) middle.append(spacer(),h('kbd','',key))
    const theme = button(this.root.dataset.theme === 'dark'?'sun':'theme',t('toggleTheme'),() => commands.execute('toggleTheme'))
    const actions = layout.zen ? [button('left',t('exitZen'),() => layout.focusMode(false),'',true)] :
      [commands.button('toggleSide'),commands.button('togglePanel'),commands.button('toggleAux'),
        commands.button('layoutMenu'),h('span','separator'),commands.button('zen'),theme]
    this.top.replaceChildren(h('div','line brand',brand,...(layout.zen ? [] : items)),
      middle,h('div','line top-actions',...actions,this.windowControls.el))
    this.controlState()
  }
  controlState() {
    const {hidden,panel,aux} = this.app.layout.values
    for (const [id,value] of Object.entries({toggleSide:!hidden,togglePanel:panel,toggleAux:aux})) {
      const b = this.top.querySelector('[data-command="'+id+'"]')
      b?.setAttribute('aria-pressed',value)

    }
  }
  activity() {
    const {layout,commands,t,menu} = this.app
    const activity = layout.navigation
    this.rail.hidden = !layout.values.rail || layout.zen
    const signature = JSON.stringify([this.app.prefs.values.lang,this.rail.hidden,activity,activity.map(id=>layout.visible(id))])
    if (signature===this.railSignature) return
    this.railSignature = signature
    const items = activity.map(id => {
      const b = commands.button(id)
      b.onclick = () => {
        layout.show(id,true)
        if (layout.visible(id)) this.views[id].focus()
        else this.app.pages.current?.focus()
      }
      b.dataset.view = id
      b.classList.toggle('current',layout.visible(id))
      b.setAttribute('aria-pressed',layout.visible(id))
      this.docks.draggable(b,id,true)
      return b
    })
    this.rail.replaceChildren(...items)
    this.rail.oncontextmenu = e => {
      e.preventDefault()
      const candidates = layout.known
      const active = new Set(activity)
      menu.show(e,[...candidates.filter(id => (layout.zone(id) || 'main') === 'main').map(id => ({
        label:t(id),glyph:active.has(id) ? 'check' : 'add',run:() => layout.toggleActivity(id)
      })),null,...commands.items(['toggleRail','toggleSide','reset'])])
    }
  }
  divider(key) {
    const {layout,t} = this.app
    const horizontal = key === 'height'
    let pending
    const side = key === 'side'
    const aux = key === 'auxWidth'
    const region = side ? this.aside : aux ? this.aux : this.panel.el
    const sign = () => (!side && (aux || layout.values.dock !== 'left')) ? -1 : 1
    const available = () => side || aux ? this.main.clientWidth : horizontal ? this.dock.clientHeight : this.dock.clientWidth
    return grip(horizontal ? 'y' : 'x',
      () => sign()*(horizontal ? region.offsetHeight : region.offsetWidth),
      size => {
        pending = layout.dimension(key,sign()*size,available())
        this.dimensions({[key]:pending})
      },
      () => {
        if (pending!==undefined) layout.update({[key]:pending})
        pending = undefined
      },t(side ? 'resizeSide' : aux ? 'resizeAux' : 'resizePanel'),() => layout.update({[key]:config.layout[key]}),
      () => { pending = undefined;this.dimensions() })
  }
  dimensions(preview) {
    const {layout} = this.app
    const v = preview ? {...layout.values,...preview} : layout.values
    const total = this.main.clientWidth
    const rail = this.rail.offsetWidth
    const panelSide = v.panel && v.dock!=='bottom' && !layout.zen
    const required = config.limits.pageMinWidth + (panelSide?config.limits.minPanelWidth:0)
    const dividers = config.limits.dividerWidth * (Number(!this.aside.hidden)+Number(panelSide))
    const limit = layout.dimension('side',total-rail-required-dividers,total)
    const side = Math.min(layout.dimension('side',v.side,total),limit)
    if (layout.effectiveSide!==side || layout.sideLimit!==limit) {
      layout.effectiveSide = side
      layout.sideLimit = limit
      this.app.events.emit('sideSize')
    }
    const width = layout.dimension('auxWidth',v.auxWidth,total)
    const room = total - rail - (this.aside.hidden?0:side)
    const height = this.main.clientHeight
    this.aside.style.width = side+'px'
    this.aux.style.width = width+'px'
    const overlay = !v.pinned || room-width < required + dividers + config.limits.dividerWidth
    this.aux.classList.toggle('floating',overlay)
    this.auxGrip.classList.toggle('floating',overlay)
    const dismiss = this.aux.querySelector('.dismiss-aux')
    if (dismiss) dismiss.hidden = !overlay
    this.main.style.setProperty('--aux-width',width+'px')
    const bottom = v.dock === 'bottom'
    this.panel.el.style.height = bottom ? layout.dimension('height',v.height,height)+'px' : ''
    const available = room - (!this.aux.hidden && !overlay?width:0)
    const panelWidth = Math.min(layout.dimension('panelWidth',v.panelWidth,available),
      Math.max(config.limits.minPanelWidth,available-config.limits.pageMinWidth-dividers-(!this.aux.hidden && !overlay?config.limits.dividerWidth:0)))
    this.panel.el.style.width = bottom ? '' : panelWidth+'px'
    this.app.commands.refresh('splitRight')
  }
  arrange(keys) {
    const {layout} = this.app
    const state = layout.values
    this.main.classList.toggle('rail-hidden',!state.rail)
    this.root.classList.toggle('zen',layout.zen)
    this.aside.hidden = this.sideGrip.hidden = state.hidden || layout.zen
    this.aux.hidden = this.auxGrip.hidden = !state.aux || layout.zen
    if (keys.includes('zen')) this.header()
    this.controlState()
    this.activity()
    this.docks.render({main:this.aside,aux:this.aux,bottom:this.panel.el},keys)
    if (keys.includes('dock')) {
      this.dock.dataset.dock = state.dock
      this.panelGrip?.remove()
      this.panelGrip = this.divider(state.dock === 'bottom' ? 'height' : 'panelWidth')
      this.panel.el.before(this.panelGrip)
    }
    this.panel.el.hidden = this.panelGrip.hidden = !state.panel || layout.zen
    this.docks.sync()
    this.dimensions()
  }
  statusBar() {
    const {t,commands} = this.app
    const bell = commands.button('notifications')
    bell.append(this.unread)
    const density = button('list',t(this.app.prefs.values.density),() => commands.execute('density'),'',true)
    density.title = t('density')
    this.state = button(null,'',() => {
      const failed = [...this.writes.values()].includes('saveFailed')
      if (failed) commands.execute('retrySave')
      else commands.execute('notifications')
    },'state',true)
    this.writeStatus()
    this.status.replaceChildren(commands.button('output',true),h('span','separator'),this.state,
      spacer(),density,commands.button('language',true),bell)
  }
  writeStatus() {
    if (!this.state) return
    const values = [...this.writes.values()]
    const id = values.includes('saveFailed')?'saveFailed':values.includes('pending')?'pending':'ready'
    this.state.role = 'button'
    this.state.setAttribute('aria-live','polite')
    this.state.textContent = this.app.t(id)
    this.state.title = this.state.ariaLabel = this.app.t(id==='saveFailed'?'retrySave':id)
    this.state.classList.toggle('failed',id==='saveFailed')
  }
}
