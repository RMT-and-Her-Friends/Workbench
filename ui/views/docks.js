import {config,menus} from '../resources.js'
import {button,h} from '../dom.js'
import {packageView} from './packages.js'
import {drag,grip,tabKeys} from './components.js'
import {zones} from '../model/layout.js'

export class Docks {
  mounted = new Set()
  observed = new Map()
  observers = new Map()
  sections = new Map()
  constructor(app) {
    this.app = app
    this.views = {extensions:packageView(app)}
    app.scope.own(app.events.on('catalog',ids=>{
      for (const section of this.sections.values()) {
        const id = section.dataset.id
        if (app.viewActions.get(id)?.some(key=>ids.has(key)))
          this.actions(section,id)
      }
    }))
    app.scope.own(()=>{
      for (const observer of this.observers.values()) observer.disconnect()
    })
    this.stripObserver = new ResizeObserver(entries => {
      for (const {target} of entries) this.fit(target)
    })
    app.scope.own(()=>this.stripObserver.disconnect())
  }
  observer(root) {
    if (this.observers.has(root)) return this.observers.get(root)
    const observer = new IntersectionObserver(entries=>{
      for (const entry of entries) {
        const item = this.observed.get(entry.target)
        if (item?.observer!==observer || !this.app.layout.visible(item.id)) continue
        const {id} = item
        item.near = entry.isIntersecting
        if (entry.isIntersecting) this.mount(id)
        else if (!entry.target.contains(document.activeElement)) this.suspend(id)
      }
    },{root,rootMargin:config.limits.viewPreload+'px 0px'})
    this.app.scope.listen(root,'focusout',event=>{
      const el = event.target.closest('.side-view')
      const item = this.observed.get(el)
      if (item?.near===false && !el.contains(event.relatedTarget)) this.suspend(item.id)
    })
    this.observers.set(root,observer)
    return observer
  }
  fit(strip) {
    const tab = strip.querySelector('.chosen')
    if (!tab || !strip.isConnected) return
    const header = strip.parentElement
    const list = strip.nextElementSibling
    const size = header.querySelector('.view-menu').offsetWidth
    if (!size) return
    const actions = [...header.querySelectorAll('[data-command]')]
    const available = strip.clientWidth + list.offsetWidth + actions.reduce((sum,b)=>sum+b.offsetWidth,0)
    const last = strip.lastElementChild
    const needed = last.offsetLeft+last.offsetWidth
    const reserve = Math.max(config.limits.viewTitleMin,Math.min(needed,tab.offsetWidth))
    const room = Math.max(0,Math.floor((available-reserve-(needed>reserve ? size : 0))/size))
    const shown = Math.min(actions.length,room)
    actions.forEach((button,i)=>{ if (button.hidden!==(i>=shown)) button.hidden = i>=shown })
    const fits = needed<=available-shown*size
    if (list.hidden!==fits) list.hidden = fits
    if (!list.hidden) strip.scrollLeft = Math.max(0,tab.offsetLeft-(strip.clientWidth-tab.offsetWidth)/2)
  }
  render(nodes,keys) {
    const {layout} = this.app
    if (keys.includes('locale')) {
      for (const id of this.mounted) this.suspend(id)
      for (const [el,item] of this.observed) item.observer.unobserve(el)
      this.observed.clear()
    }
    this.rendered ??= {}
    const focused = document.activeElement
    const tabId = focused?.closest('.section-label')?.id
    for (const zone of zones) {
      const el = nodes[zone], groups = layout.values.sections[zone]
      el.dataset.zone = zone
      if (!layout.isOpen(zone)) {
        if (this.rendered[zone]) el.replaceChildren()
        this.rendered[zone] = null
        continue
      }
      if (groups === this.rendered[zone] && !keys.includes('locale') && !keys.includes('hiddenViews') && !(zone==='aux' && keys.includes('pinned'))) continue
      this.rendered[zone] = groups
      this.renderGroups(el,zone,layout.renderGroups[zone])
    }
    for (const [id,section] of this.sections) if (!section.isConnected) {
      this.stripObserver.unobserve(section.querySelector('.section-tabs'))
      this.sections.delete(id)
    }
    if (tabId && !focused.isConnected) document.getElementById(tabId)?.focus({preventScroll:true})
  }
  menu(id,anchor) {
    const {layout,t,menu,commands} = this.app
    const zone = layout.zone(id), groups = layout.renderGroups[zone], group = layout.shown.get(id)
    if (!group) return
    const pos = groups.indexOf(group), at = group.tabs.indexOf(id)
    const options = zones.filter(z => z !== zone).map(z => ({
      label:t('moveView',{area:t(z)}),glyph:{main:'sidebar',aux:'dockRight',bottom:'panel'}[z],
      run:() => layout.move(id,z)
    }))
    if (layout.group(id).tabs.length>1) {
      options.push(null,...zones.filter(z=>z!==zone).map(z=>({
        label:t('moveContainer',{area:t(z)}),glyph:'move',run:()=>layout.moveContainer(group.id,z)
      })))
    }
    if (group.tabs.length > 1) {
      options.push(null,...group.tabs.map(k => ({
        label:t(k),glyph:k===group.active?'check':'right',run:() => layout.show(k)
      })),null,{glyph:'splitDown',label:t('splitView'),run:() => layout.move(id,zone,id,'after')})
      if (at>0) options.push({glyph:'left',label:t('tabBefore'),run:() => layout.move(id,zone,group.tabs[at-1],'left')})
      if (at<group.tabs.length-1) options.push({glyph:'right',label:t('tabAfter'),run:() => layout.move(id,zone,group.tabs[at+1],'right')})
    }
    if (pos>0) options.push({glyph:'up',label:t('beforeView'),run:() => layout.move(id,zone,groups[pos-1].active)})
    if (pos<groups.length-1) options.push({glyph:'down',label:t('afterView'),run:() => layout.move(id,zone,groups[pos+1].active,'after')})
    for (const other of groups) if (other!==group) options.push({
      glyph:'merge',label:t('mergeView',{view:t(other.active)}),run:() => layout.move(id,zone,other.active,'join')
    })
    if (zone === 'bottom') options.push(null,...commands.items(menus.panel))
    options.push(null,{label:t('hideView'),glyph:'close',run:()=>layout.hide(id)})
    const header = this.sections.get(group.id)?.firstChild
    const overflow = group.active===id && header
      ? [...header.querySelectorAll('[data-command][hidden]')].map(b=>b.dataset.command)
      : this.app.viewActions.get(id) || []
    const actions = commands.items(overflow)
    if (actions.length) options.unshift(...actions,null)
    menu.show(anchor,[...options,null,...commands.items(['layoutMenu'])])
  }
  draggable(node,id,rail = false,container = null) {
    const {layout,t} = this.app
    if (!rail && !container) {
      node.dataset.section = id
      node.oncontextmenu = e => {e.preventDefault(); this.menu(id,e)}
    }
    node.title = container ? t('containerDrag') : t(id)+' · '+t('moveHint')
    let target, before, marker, hint, ghost, placement, bottomEdge
    const clear = () => {
      marker?.classList.remove('insert-view','drop-target')
      marker = null
      hint?.remove()
      ghost?.remove()
      hint = ghost = null
    }
    drag(node,e => {
      marker?.classList.remove('insert-view','drop-target')
      target = before = marker = null
      placement = 'before'
      bottomEdge = false
      if (!hint) {
        hint = h('div','dock-preview')
        ghost = h('div','view-ghost',t(id))
        document.body.append(hint,ghost)
      }
      const x = e.clientX, y = e.clientY
      ghost.style.left = Math.min(x+config.limits.resizeStep,innerWidth-ghost.offsetWidth)+'px'
      ghost.style.top = Math.min(y+config.limits.resizeStep,innerHeight-ghost.offsetHeight)+'px'
      const {main} = this.app.frame
      const area = main.getBoundingClientRect()
      hint.hidden = true
      if (x<area.left || x>=area.right || y<area.top || y>=area.bottom) return
      const hover = document.elementFromPoint(x,y)
      if (hover?.closest('.rail')) {
        if (container) return
        target = 'rail'
        marker = [...this.app.frame.rail.querySelectorAll('[data-view]')].find(n => {
          const b = n.getBoundingClientRect()
          return n.dataset.view !== id && y < b.top+b.height/2
        })
        marker?.classList.add('drop-target')
        before = marker?.dataset.view
        return
      }
      const zone = hover?.closest('[data-zone]')
      const s = layout.values
      const bounds = this.app.pages.el.getBoundingClientRect()
      let box = zone?.getBoundingClientRect()
      if (zone) {
        target = zone.dataset.zone
        const section = hover.closest('.view-section')
        if (section) {
          const b = section.getBoundingClientRect()
          const header = hover.closest('.section-title')
          const tab = hover.closest('[data-section]')
          const near = Math.min(config.limits.dropEdgeRatio*b.height,section.firstChild.offsetHeight)
          before = section.dataset.id
          if (container) {
            if (section.dataset.container===container) {target=null;return}
            const after = y-b.top>=b.height/2
            placement = after ? 'after':'before'
            box = {left:b.left,top:after?b.bottom-near:b.top,width:b.width,height:near}
          } else if (header && tab && tab.dataset.section !== id && section.querySelectorAll('[data-section]').length>1) {
            before = tab.dataset.section
            const rect = tab.getBoundingClientRect()
            placement = x<rect.left+rect.width/2 ? 'left' : 'right'
            box = {left:(placement==='left'?rect.left:rect.right)-1,top:rect.top,width:2,height:rect.height}
          } else if (y-b.top<near && (!header || y-b.top<config.limits.tabDrag) || b.bottom-y<near) {
            const after = b.bottom-y<near
            placement = after ? 'after':'before'
            box = {left:b.left,top:after?b.bottom-near:b.top,width:b.width,height:near}
          } else {
            placement = 'join'
            box = b
          }
        }
      } else {
        const fraction = config.limits.dropEdgeRatio
        const fromLeft = x-bounds.left, fromRight = bounds.right-x
        const left = fromLeft<fromRight
        const side = left ? 'main' : 'aux'
        const depth = bounds.bottom-y
        if (depth < bounds.height*fraction && depth <= Math.min(fromLeft,fromRight)) {
          target = 'bottom'
          bottomEdge = true
          const height = layout.dimension('height',s.height,area.height)
          box = {left:bounds.left,top:bounds.bottom-height,width:bounds.width,height}
        } else if (Math.min(fromLeft,fromRight) < bounds.width*fraction) {
          target = side
          const width = side==='main' ? layout.dimension('side',s.side,area.width) : layout.dimension('auxWidth',s.auxWidth,area.width)
          box = {left:left ? bounds.left : bounds.right-width,top:bounds.top,width,height:bounds.height}
        }
      }
      if (!box) return
      hint.textContent = box.width<config.limits.minSide || box.height<config.limits.viewMinHeight/2 ? '' :
        t(placement==='join'?'joinTab':target)
      ghost.textContent = [t(id),t(placement==='join'?'joinTab':placement==='after'?'newBelow':
        placement==='before' && before?'newAbove':target)].join(' · ')
      hint.hidden = false
      for (const k of ['left','top','width','height']) hint.style[k] = box[k]+'px'
    },(_,cancel) => {
      clear()
      if (!cancel && target && container) layout.moveContainer(container,target,before,placement==='after',bottomEdge)
      else if (!cancel && target === 'rail') {
        if (layout.zone(id) !== 'main') layout.move(id,'main')
        layout.reorder(id,before)
      } else if (!cancel && target) layout.move(id,target,before,placement,bottomEdge)
      target = null
    },container ? 'button' : undefined)
    return node
  }
  actions(section,id) {
    const {commands,viewActions} = this.app
    const header = section.firstChild
    for (const node of header.querySelectorAll('[data-command]')) node.remove()
    const more = header.querySelector('.view-menu')
    for (const key of viewActions.get(id) || [])
      if (Object.hasOwn(commands.catalog,key)) more.before(commands.button(key))
    if (section.isConnected) this.fit(header.firstChild)
  }
  section(group,zone,first) {
    const {layout,t} = this.app
    const id = group.active, multiple = group.tabs.length>1
    const signature = JSON.stringify([zone,first,group.tabs,id,this.app.prefs.values.lang,zone==='aux' && first && layout.values.pinned])
    const cached = this.sections.get(group.id)
    if (cached?.signature===signature) return cached
    if (cached) this.stripObserver.unobserve(cached.querySelector('.section-tabs'))
    const header = h('header','section-title')
    this.draggable(header,id,false,group.id)
    const strip = h('div','section-tabs')
    strip.role = 'tablist'
    strip.onkeydown = tabKeys
    strip.setAttribute('aria-label',t('viewTabs'))
    strip.onwheel = e => {
      if (strip.scrollWidth<=strip.clientWidth || !e.deltaY) return
      e.preventDefault()
      strip.scrollLeft += e.deltaY
    }
    for (const key of group.tabs) {
      const selected = key === id
      const tab = button(null,t(key),() => {
        if (!selected) layout.show(key)
        else this.views[key].focus()
      },'section-label',true)
      tab.classList.toggle('chosen',selected)
      tab.id = 'view-tab-'+key
      tab.role = 'tab'
      tab.tabIndex = selected?0:-1
      tab.setAttribute('aria-selected',selected)
      if (selected) tab.setAttribute('aria-controls','view-'+key)
      this.draggable(tab,key)
      strip.append(tab)
    }
    const list = button('down',t('viewTabs'),e=>this.app.menu.show(e.currentTarget,group.tabs.map(key=>({
      label:t(key),glyph:key===id?'check':'right',run:()=>layout.show(key)
    }))))
    list.hidden = true
    header.append(strip,list)
    if (zone === 'aux' && first) {
      const pinned = layout.values.pinned
      const pin = button('pin',t(pinned?'unpinAux':'pinAux'),() => layout.update({pinned:!pinned}))
      pin.setAttribute('aria-pressed',pinned)
      header.append(pin,button('close',t('toggleAux'),()=>layout.update({aux:false}),'dismiss-aux'))
    }
    header.append(button('more',t('layoutMenu'),e => this.menu(id,e.currentTarget),'view-menu'))
    if (zone === 'bottom' && first) header.append(button('close',t('togglePanel'),() => layout.update({panel:false})))
    const section = h('section','view-section',header)
    section.dataset.container = group.id
    section.signature = signature
    this.sections.set(group.id,section)
    this.stripObserver.observe(strip)
    section.dataset.id = id
    section.classList.toggle('tabbed',multiple)
    this.actions(section,id)
    const body = this.views[id].el
    body.id = 'view-'+id
    body.role = 'tabpanel'
    body.setAttribute('aria-labelledby','view-tab-'+id)
    section.append(body)
    return section
  }
  renderGroups(el,zone,groups) {
    const {commands,t,layout} = this.app
    const sections = groups.map((g,i) => this.section(g,zone,!i))
    const children = []
    for (const section of sections) {
      const key = section.dataset.id
      if (section!==sections.at(-1)) {
        const apply = height => {
          section.style.flex = height ? '0 0 '+height+'px' : ''
        }
        apply(layout.group(key).height)
        let size
        const resize = section.grip ??= grip('y',() => section.offsetHeight,n => {
          size = Math.max(config.limits.viewMinHeight,Math.min(n,el.clientHeight-config.limits.viewMinHeight))
          apply(size)
        },() => layout.saveHeight(key,size),t('resizeView'),() => {
          size = undefined
          apply()
        },() => { size=undefined;apply(layout.group(key)?.height) })
        children.push(section,resize)
      } else {
        section.style.flex = ''
        children.push(section)
      }
    }
    if (!children.length) children.push(h('div','empty',t('emptyPane'),commands.button('layoutMenu',true),
      zone==='aux' ? button('close',t('toggleAux'),()=>layout.update({aux:false}),'dismiss-aux') : null))
    const kept = new Set(children)
    for (const child of [...el.children]) if (!kept.has(child)) child.remove()
    children.forEach((child,index)=>{
      if (el.children[index]!==child) el.insertBefore(child,el.children[index]||null)
    })
  }
  mount(id) {
    if (this.mounted.has(id)) return
    this.mounted.add(id)
    this.views[id]?.mount()
  }
  suspend(id) {
    if (this.mounted.delete(id)) this.views[id]?.suspend?.()
  }
  sync() {
    const {layout} = this.app
    for (const [el,{id,observer}] of this.observed) if (!layout.visible(id) || !observer.root.contains(el)) {
      observer.unobserve(el)
      this.observed.delete(el)
    }
    for (const id of this.mounted) if (!layout.visible(id)) this.suspend(id)
    for (const zone of zones) if (layout.isOpen(zone)) {
      for (const group of layout.renderGroups[zone]) {
        const id = group.active, view = this.views[id]
        if (!view.deferred) this.mount(id)
        else if (!this.observed.has(view.el)) {
          const observer = this.observer(view.el.closest('[data-zone]'))
          this.observed.set(view.el,{id,observer})
          observer.observe(view.el)
        }
      }
    }
  }
}
