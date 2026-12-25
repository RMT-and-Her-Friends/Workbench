import {config,icons} from '../resources.js'
import {h} from '../dom.js'
import {zones} from '../model/layout.js'
import {Groups} from '../model/groups.js'
import {validContributionId} from './services.js'
import {Failure} from '../protocol.js'

// Mount lifetime is separate from registration lifetime. No business data is serialized here.
function surface(app,owner,render,className,state={}) {
  const el = h('section',className)
  el.tabIndex = -1
  let lifetime
  function suspend() {
    lifetime?.abort()
    lifetime = null
    el.replaceChildren()
  }
  function mount() {
    suspend()
    lifetime = new AbortController()
    const {signal} = lifetime
    const root = h('div','contribution')
    el.append(root)
    const reload = app.events.on('reloadSurface',id=>{if (id===owner && !signal.aborted) mount()})
    const lost = app.events.on('surfaceLost',id=>{
      if (id!==owner) return
      suspend()
      const retry=h('button','',app.t('retry'))
      retry.onclick=mount
      lifetime = new AbortController()
      const resume = app.events.on('reloadSurface',key=>{if (key===owner) mount()})
      lifetime.signal.addEventListener('abort',resume,{once:true})
      el.append(retry)
    })
    signal.addEventListener('abort',()=>{reload();lost()},{once:true})
    const failed = error => {
      if (signal.aborted) return
      suspend()
      const retry=h('button','',app.t('retry'))
      retry.onclick=mount
      el.append(h('span','',app.t('renderFailed')),retry)
      app.notices.report(error)
    }
    try {
      Promise.resolve(render(root,{lang:app.prefs.values.lang,signal,state,failed})).catch(failed)
    } catch (error) { failed(error) }
  }
  el.dispose = suspend
  return {el,mount,suspend,deferred:true,focus:() => (el.querySelector('iframe') || el).focus()}
}

export const suspendRegistration = Symbol('suspendRegistration')
const entry = (kind,def) => ({zone:'main',key:'',glyph:'blocks',actions:[],...def,kind})

export function validateManifestItems(app,{commands=[],pages=[],views=[]},replacing) {
  const items = [...commands.map(v=>entry('command',v)),...pages.map(v=>entry('page',v)),...views.map(v=>entry('view',v))]
  validate(app,items,true,replacing)
}

function validate(app,items,manifest=false,replacing) {
  const ids = new Set()
  const exists = id => Object.hasOwn(app.commands.catalog,id) && (!replacing || app.sources.get(id)!==replacing)
  for (const {id,kind,title,glyph,key,keyScope,zone,container,menu,hidden,run,render} of items) {
    if (!validContributionId(id) || ids.has(id) || exists(id)
      || !Object.hasOwn(icons,glyph) || typeof key!=='string'
      || !config.locales.every(lang => typeof title?.[lang]==='string' && title[lang].trim())
      || (kind==='view' && !zones.includes(zone))
      || (container!==undefined && !validContributionId(container))
      || (hidden!==undefined && typeof hidden!=='boolean')
      || (menu!==undefined && !config.topMenus.includes(menu))
      || (keyScope!==undefined && keyScope!=='page' && !zones.includes(keyScope))
      || (!manifest && typeof (kind==='command'?run:render)!=='function')) throw new Failure('invalid',id)
    ids.add(id)
  }
    for (const {actions,id} of items) if (!Array.isArray(actions) ||
      actions.some(key => typeof key!=='string' || (!ids.has(key) && !exists(key)))) throw new Failure('invalid',id)
    for (const {kind,id,hidden,key} of items) if (kind==='command' && hidden===true && typeof key==='string' && key!=='')
      throw new Failure('invalid',id)
  }

function forgetPages(app,ids) {
  const remove = groups => groups.removeMany(groups.all.flatMap(group =>
    group.tabs.filter(t=>ids.has(t.id)).map(({id})=>({id,group}))))
  remove(app.groups)
  if (app.savedPages) {
    const snapshot = new Groups({emit(){}},app.savedPages,app.pageTypes)
    remove(snapshot)
    app.savedPages = snapshot.serialize()
    app.events.emit('session')
  }
}

export function forgetPositions(app,previous,next={}) {
  const ids = entries => Array.isArray(entries) ? entries.map(v=>v?.id).filter(validContributionId) : []
  const gone = kind => {
    const keep = new Set(ids(next[kind]))
    return new Set(ids(previous[kind]).filter(id=>!keep.has(id) && !app.sources.has(id)))
  }
  const pages = gone('pages')
  if (pages.size) forgetPages(app,pages)
  app.layout.changeViews([],gone('views'))
}

export function createContributions(app) {
  const {commands,layout,frame,events,groups,prefs,pageTypes,scope,context,sources,viewActions} = app
  const batches = new Set()
  scope.own(() => {for (const batch of [...batches]) batch.dispose()})

  function attach(owner,items) {
    if (context.closing || typeof owner!=='string' || !owner.trim() || !items.length) throw new Failure('invalid')
    validate(app,items)
    const views = items.filter(item=>item.kind==='view')
    const pages = new Set(items.filter(item=>item.kind==='page').map(item=>item.id))
    const ids = new Set(items.map(item=>item.id))
    const off = []
    const batch = {owner,dispose}
    function dispose(mode) {
      if (!batches.delete(batch)) return
      for (const unregister of off.reverse()) unregister()
      for (const {id} of items) sources.delete(id)
      if (!context.disposing && mode===suspendRegistration) {
        for (const id of pages) pageTypes.delete(id)
        if (pages.size) events.emit('groups')
        if (views.length) layout.suspendViews(new Set(views.map(v=>v.id)))
      } else if (!context.disposing) {
        if (pages.size) forgetPages(app,pages)
        layout.changeViews([],new Set(views.map(v=>v.id)))
      }
      for (const {id} of views) {
        frame.views[id]?.suspend()
        delete frame.views[id]
        viewActions.delete(id)
      }
      for (const {id} of items) {
        pageTypes.delete(id)
        delete commands.catalog[id]
        prefs.titles.delete(id)
      }
      if (!context.disposing) events.emit('catalog',ids)
    }
    batches.add(batch)
    try {
      for (const {id,title,kind,glyph,key,keyScope,render,actions,run,menu,hidden} of items) {
        prefs.titles.set(id,{...title})
        commands.catalog[id] = {glyph,key,keyScope,menu,...(kind==='command' && hidden===true ? {hidden:true} : {})}
        sources.set(id,owner)
        let handler = run
        if (kind==='page') {

          for (const tab of groups.views.filter(tab=>tab.id===id))
            tab.state=app.snapshots.bind(owner,id,tab)
          pageTypes.set(id,(_,tab) => {
            tab.state = app.snapshots.bind(owner,id,tab)
            const page = surface(app,owner,render,'page-content',tab.state)
            page.mount()
            return page.el
          })
          handler = () => groups.open(id)
        } else if (kind==='view') {
          viewActions.set(id,[...actions])
          frame.views[id] = surface(app,owner,render,'side-view',app.surfaceStates[id] = app.snapshots.bind(owner,id))
          handler = () => { layout.show(id);frame.views[id]?.focus() }
        }
        off.push(commands.register(id,handler))
      }
    } catch (error) {
      for (const unregister of off.reverse()) unregister()
      batches.delete(batch)
      for (const {id} of items) {
        sources.delete(id)
        pageTypes.delete(id)
        delete commands.catalog[id]
        prefs.titles.delete(id)
        viewActions.delete(id)
        delete frame.views[id]
      }
      throw error
    }
    layout.changeViews(views,new Set())
    if (pages.size && groups.views.some(tab => pages.has(tab.id))) {
      events.emit('groups')
      events.emit('context')
    }
    events.emit('catalog',ids)
    return dispose
  }

  const single = (kind,def) => attach(def?.owner || def?.id?.split?.('.')[0],[entry(kind,def)])
  return Object.freeze({
    page:def=>single('page',def),
    view:def=>single('view',def),
    command:def=>single('command',def),
    register:(owner,{pages=[],views=[],commands=[]}) => attach(owner,[
      ...commands.map(def=>entry('command',def)),...pages.map(def=>entry('page',def)),...views.map(def=>entry('view',def))
    ]),
    remove(owner) {
      app.extensions?.remove(owner)
      for (const batch of [...batches]) if (batch.owner===owner) batch.dispose()
    }
  })
}
