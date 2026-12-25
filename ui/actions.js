import {config,menus} from './resources.js'
import {selectPreference} from './views/preferences.js'

export function registerActions(app) {
  const {commands,groups,prefs,dialogs,layout,t,events} = app
  const cmd = (id,run,when) => commands.register(id,run,when)
  const close = predicate => {
    const removing = groups.tabs(groups.current).filter(predicate).map(({id}) => ({id,group:groups.current}))
    return app.packages.closeTabs(removing)
  }
  for (const id of config.pages) cmd(id,() => groups.open(id))
  cmd('close',() => close(tab => tab.id === groups.active),() => !!groups.active)
  cmd('closeOthers',() => close(tab => tab.id !== groups.active && !tab.pinned),
    () => groups.tabs(groups.current).some(tab => tab.id !== groups.active && !tab.pinned))
  cmd('closeAll',() => close(() => true),() => groups.tabs(groups.current).length>0)
  cmd('closeGroup',() => {
    if (!groups.current.tabs.length) return groups.closeEmpty(groups.current)
    return app.packages.closeTabs(groups.current.tabs.map(({id}) => ({id,group:groups.current})))
  },() => groups.multiple)
  cmd('pin',() => groups.pin(),() => !!groups.active)
  cmd('moveTab',() => {
    const {current,active} = groups
    return dialogs.picker(t('moveTab'),groups.all.map((group,i) => ({
      label:t('groupNumber',{index:i+1}),glyph:'move',group,
      detail:groups.activeId(group) && t(groups.activeId(group)),run:() => groups.move(current,active,group)
    })).filter(item => item.group !== current))
  },() => groups.multiple && !!groups.active)
  for (const [id,axis] of [['splitRight','x'],['splitDown','y']]) {
    cmd(id,group => groups.split(axis,group),group => groups.fits(group || groups.current,axis))
  }
  cmd('merge',async () => {
    if (groups.merge()) return
    const current = groups.current, tabs = groups.views
    if (!await dialogs.confirm('merge',t('mergeDuplicates'))) return
    if (!await app.packages.confirmDirty()) return
    const now = groups.views
    if (current===groups.current && tabs.length===now.length && tabs.every((tab,i)=>tab===now[i]))
      groups.merge(true)
  },() => groups.multiple)
  cmd('nextTab',() => groups.cycle(1),() => groups.tabs(groups.current).length>1)
  cmd('prevTab',() => groups.cycle(-1),() => groups.tabs(groups.current).length>1)
  cmd('nextGroup',() => groups.cycle(1,true),() => groups.multiple)
  cmd('prevGroup',() => groups.cycle(-1,true),() => groups.multiple)
  cmd('focus',() => events.emit('focusPage',groups.current))
  cmd('palette',() => dialogs.picker(t('commandCenter'),commands.items()))
  cmd('reloadSettings',async () => {
    if (await dialogs.confirm('reloadSettings',t('reloadSettingsHint'))) await prefs.reload()
  })
  cmd('resetSettings',async () => { if (await dialogs.confirm('resetSettings')) prefs.reset() })
  cmd('resetShortcuts',async () => { if (await dialogs.confirm('resetShortcuts')) prefs.setBindings({}) })
  cmd('language',() => selectPreference(app,'lang'))
  cmd('theme',() => selectPreference(app,'theme'))
  cmd('density',() => selectPreference(app,'density'))
  cmd('toggleTheme',() => prefs.set('theme',app.frame.root.dataset.theme==='dark'?'light':'dark'))
  cmd('toggleAux',() => layout.update({aux:!layout.values.aux}))
  cmd('zen',() => {layout.focusMode();events.emit('focusPage',groups.current)})
  cmd('layoutMenu',() => app.menu.show(app.frame.top.querySelector('[data-command="layoutMenu"]') || app.frame.top,commands.items(menus.layout)))
  cmd('saveLayout',async () => {
    app.savedPages = structuredClone(groups.serialize())
    layout.store()
    await app.flushLayout()
    app.notices.info('layoutSaved')
  })
  cmd('restoreLayout',async() => {
    if (!await app.packages.confirmDirty()) return
    layout.update(layout.saved)
    if (app.savedPages) groups.restore(app.savedPages)
  },() => !!layout.saved)
  cmd('retrySave',() => app.flush())
  cmd('installPackage',() => app.packages.pick(false),() => !app.packages.pending)
  cmd('installFolder',() => app.packages.pick(true),() => !app.packages.pending)
  cmd('refreshPackages',() => app.packages.refresh(),() => !app.packages.pending)
  for (const key of layout.known) cmd(key,() => {
    layout.show(key)
    app.frame.views[key].focus()
  })
  cmd('toggleSide',() => layout.update({hidden:!layout.values.hidden}))
  cmd('togglePanel',() => layout.update({panel:!layout.values.panel}))
  cmd('toggleRail',() => layout.update({rail:!layout.values.rail}))
  cmd('sideRight',() => layout.swap())
  for (const [key,dock] of [['panelBottom','bottom'],['panelLeft','left'],['panelRight','right']])
    cmd(key,() => layout.update({dock,panel:true}))
  cmd('reset',() => layout.reset())
  cmd('clearOutput',() => app.frame.panel.clear())
  cmd('hideToTray',() => window.rmtPost('tray:hide'),() => !!app.context.tray)
  cmd('quit',() => app.close())
}
