import {request} from '../protocol.js'
import {button,h,icon} from '../dom.js'

export function packageView(app) {
  const {t,packages,prefs,menu,commands,scope,events,notices} = app
  const el = h('section','side-view extensions')
  el.tabIndex = -1
  const cache=new Map()
  let tools,language
  function describe(handle,task) {
    const progress=task.data?.progress ?? (typeof task.data==='number'?task.data:null)
    const origin=task.shared?t('taskShared'):t('taskWindow',{id:task.window?.slice(-8)})
    return [task.name,handle.slice(-8),task.caller,origin,t('task.'+task.state),
      progress==null?null:String(progress),t(task.cancellable?'taskCanCancel':'taskCannotCancel')].filter(Boolean).join(' · ')
  }
  function row(item) {
    const {manifest,enabled,state} = item
    const {id,version} = manifest
    const title = manifest.title?.[prefs.values.lang] || id
    const action = enabled ? 'packageDisable' : 'packageEnable'
    const toggle = button(null,t(action),notices.guard(()=>packages.change(enabled?'disable':'enable',item)),'',true)
    const runtime=packages.status[id] || {}
    const tasks=Object.keys(runtime.tasks || {})
    const active=!!enabled && !app.capabilities.packagesPaused && !item.blocked
    const operation=(key,action)=>({glyph:'blocks',label:t(key),run:()=>packages.change(action,item)})
    const details=async()=>{
      const current=active && manifest.runtime ? (await request('runtime.status'))[id] || {} : {}
      return app.dialogs.choose(t('packageDetails'),[
        id+'  '+version,item.source,item.blocked?.detail,
        ...Object.keys(manifest.runtime?.entries || {}),
        ...(manifest.requires || []).map(r=>r.id+'  '+r.range),
        ...item.grants.map(k=>t('permission.'+k)),runtime.reason,
        runtime.pid && 'PID '+runtime.pid,runtime.error && t(runtime.error),
        ...Object.entries(current.tasks || {}).map(([key,task])=>describe(key,task)),
        ...current.diagnostics || [],...current.trace || [],packages.impact(id)
      ].filter(Boolean).join('\n'),['confirm'])
    }
    const more = button('more',t('packageManage',{id}),e=>menu.show(e.currentTarget,[
      {glyph:'blocks',label:t('packageDetails'),run:details},
      ...(app.capabilities.packagesPaused && enabled ? [{
        glyph:'blocks',label:t('deferDisable'),run:async()=>{
          if (await app.dialogs.confirm('deferDisable',t('deferDisableHint',{id}))) {
            await request('disable.next',{id,revision:item.revision})
            notices.info('disableScheduled',{id})
          }
        }
      }] : []),
      ...(active && manifest.runtime ? [
        operation('packagePermissions','permissions'),
        operation('packageReload','reload'),
        runtime.state==='packageActive' ? operation('packageStop','stop') : operation('retry','retry'),
        ...Object.entries(packages.status[id]?.tasks || {}).filter(([,task])=>task.cancellable)
          .map(([handle,task])=>({glyph:'close',label:t('taskCancel',{index:describe(handle,task)}),run:async()=>{
            const result=await request('task.cancel',{handle})
            if (result?.cancelled!==true) notices.info('cancelRefused')
          }}))
      ] : []),
      ...(item.previous ? [operation('packageRollback','rollback')] : []),
      ...(item.legacy ? [] : [{glyph:'reload',label:t('packageUpdate'),run:()=>packages.pick(false,item)},
      {glyph:'blocks',label:t('packageUpdateFolder'),run:()=>packages.pick(true,item)}]),
      null,{glyph:'trash',label:t('packageRemove'),run:()=>packages.change('remove',item)}
    ]))
    more.disabled = !!packages.pending
    toggle.disabled = more.disabled || (!enabled && (app.capabilities.packagesPaused || !!item.blocked))
    const status = item.blocked?.code || (enabled ? runtime.state || state || 'packageEnabled' : 'packageDisabled')
    const label = h('strong','ellipsis',title)
    label.title = id
    const entry = h('article','package-row',
      h('div','line',label,h('small','',version)),
      title===id ? null : h('small','',id),
      h('div','line',h('span','package-state '+status,t(status)+(tasks.length?' · '+tasks.length:'')),item.legacy?null:toggle,more))
    entry.dataset.package = id
    return entry
  }
  function mount() {
    const active = document.activeElement
    const selected = active?.closest('[data-package]')?.dataset.package
    const index=selected?[...active.closest('[data-package]').querySelectorAll('button')].indexOf(active):-1
    const scroll = el.scrollTop
    if (language!==prefs.values.lang) {
      cache.clear()
      language=prefs.values.lang
      tools=null
    }
    tools ??= h('div','package-tools',commands.button('installPackage',true),commands.button('installFolder'))
    for (const id of cache.keys()) if (!packages.items.has(id)) cache.delete(id)
    const entries = [...packages.items.values()].map(item=>{
      const id=item.manifest.id
      const runtime=packages.status[id] || {}
      const signature=JSON.stringify([item.state,!!packages.pending,runtime.state,runtime.pid,runtime.error,Object.keys(runtime.tasks || {}).length])
      const old=cache.get(id)
      if (old?.item===item && old.signature===signature) return old.entry
      const entry=row(item)
      cache.set(id,{item,signature,entry})
      return entry
    })
    const owners = new Set([...app.sources.values(),...(app.extensions?.list() || [])])
    for (const id of owners) if (!packages.items.has(id))
      entries.push(h('article','package-row',h('strong','',id)))
    if (!entries.length) entries.push(h('div','package-empty',icon('blocks'),h('div','',t('noExtensions'))))
    const nodes=[tools,...entries]
    const keep=new Set(nodes)
    for (const node of [...el.children]) if (!keep.has(node)) node.remove()
    nodes.forEach((node,i)=>{if (el.children[i]!==node) el.insertBefore(node,el.children[i] || null)})
    el.scrollTop=scroll
    if (selected && !active.isConnected) {
      const target=cache.get(selected)?.entry.querySelectorAll('button')[index]
      if (target?.disabled) pendingFocus={selected,index}
      else target?.focus({preventScroll:true})
    }
    if (!packages.pending && pendingFocus) {
      if (document.activeElement===document.body)
        cache.get(pendingFocus.selected)?.entry.querySelectorAll('button')[pendingFocus.index]?.focus({preventScroll:true})
      pendingFocus=null
    }
  }
  let frame,pendingFocus
  const schedule = () => {
    if (frame || !el.isConnected) return
    frame = requestAnimationFrame(()=>{frame=null;if (el.isConnected) mount()})
  }
  for (const name of ['catalog','owners','packages']) scope.own(events.on(name,schedule))
  scope.own(()=>cancelAnimationFrame(frame))
  return {el,focus:()=>el.focus(),mount}
}
