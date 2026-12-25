import {config} from '../resources.js'
import {request,exit} from '../protocol.js'
import {DeferredWrite} from './services.js'

export function lifecycle(app) {
  const {events,context,groups,prefs,notices,layout,dialogs,scope,t} = app
  const save = new DeferredWrite(config.timing.persist,
    () => request('persist',{pages:groups.serialize(),layout:layout.serialize(),
      surfaceStates:Object.fromEntries(Object.entries(app.surfaceStates).filter(([,state])=>!state?.owner)),savedPages:app.savedPages || undefined}),
    error => notices.report(error,'system'),
    state => events.emit('writeState',{source:'layout',state}))
  let changedDuringClose = false
  scope.own(events.on('session',() => {
    if (context.disposing) return
    if (context.closing) changedDuringClose = true
    else save.schedule()
  }))
  scope.own(() => save.cancel())
  const flush = async () => {
    const results = await Promise.allSettled([save.flush(),prefs.writer.flush(),app.snapshots.writer.flush()])
    const failure = results.find(r => r.status==='rejected')
    if (failure) throw failure.reason
  }
  app.flushLayout = () => save.flush()
  app.flush = flush
  app.close = async () => {
    if (context.closing) return
    if (dialogs.open) dialogs.finish(null)
    if (!context.closing && !context.confirming) {
      context.confirming = true
      if (app.packages.dirty().length || Object.values(app.packages.status).some(v=>Object.keys(v.tasks || {}).length))
        window.rmtPost('tray:show')
      window.rmtPost('close:prompt')
      try { if (!await app.packages.confirmExit()) return }
      finally { context.confirming = false }
    } else return
    window.rmtPost('close:pending')
    context.update({closing:true})
    const root = document.getElementById('workbench')
    root.inert = true
    app.menu.close()
    try {
      // A failed package operation is reported separately. Still save this session.
      await app.packages.pending?.catch(()=>{})
      do {
        changedDuringClose = false
        save.schedule()
        await flush()
      } while (changedDuringClose)
    }
    catch (error) {
      window.rmtPost('close:prompt')
      window.rmtPost('tray:show')
      const choice = await dialogs.choose(t('sessionError'),t(error.code || 'ioError'),['cancel','exitAnyway'])
      if (choice !== 'exitAnyway') {
        root.inert = false
        context.update({closing:false})
        if (changedDuringClose) save.schedule()
        return
      }
    }
    context.disposing = true
    try {scope.dispose()} finally {exit()}
  }
  const requestClose = notices.guard(app.close)
  window.rmtClose = () => {
    if (context.closing && dialogs.open) window.rmtPost('close:prompt')
    else return requestClose()
  }
  window.rmtRequestClose = () => {
    if (context.closing) return window.rmtClose()
    if (context.tray && prefs.values.closeToTray) app.commands.execute('hideToTray')
    else window.rmtClose()
  }
  window.rmtTrayState = available => {
    context.update({tray:available})
    events.emit('tray',available)
    if (!available) notices.report({code:'trayUnavailable'})
  }
  const localizeTray = () => window.rmtPost('tray:locale:'+prefs.values.lang)
  scope.own(events.on('preference',key => {if (key==='lang') localizeTray()}))
  localizeTray()
  scope.listen(window,'error',e => {if (e.error) notices.report(e.error)})
  scope.listen(window,'unhandledrejection',e => {e.preventDefault();notices.report(e.reason)})
  scope.listen(document,'visibilitychange',() => {
    if (document.hidden && !context.closing) flush().catch(notices.report)
  })
}
