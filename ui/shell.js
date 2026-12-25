import {config,languages} from './resources.js'
import {request,exit} from './protocol.js'
import {Scope,Events,Context,Preferences,Notices} from './core/services.js'
import {Commands} from './core/commands.js'
import {lifecycle} from './core/lifecycle.js'
import {Dialogs,Menu} from './dialog.js'
import {Groups} from './model/groups.js'
import {Layout} from './model/layout.js'
import {Pages,pageTypes} from './views/pages.js'
import {Workbench} from './views/workbench.js'
import {registerActions} from './actions.js'
import {createContributions} from './core/contributions.js'
import {createExtensions} from './core/extensions.js'
import {Snapshots} from './core/snapshots.js'
import {Packages} from './core/packages.js'
import {h,button} from './dom.js'

// Only the shell owns the DOM registry. External packages use the message bridge.
export let contributions
export let extensions

async function start() {
  const {desktop,snapshots,settings,settingsEpoch=0,warnings,window:capabilities={resizeEdges:true,number:1}} = await request('start')
  const events = new Events()
  const scope = new Scope()
  const prefs = new Preferences(events,settings,settingsEpoch)
  const t = prefs.t
  const notices = new Notices(events,t)
  prefs.attach(notices)
  const app = {capabilities,scope,events,prefs,t,notices,context:new Context(events)}
  app.dialogs = new Dialogs(app)
  app.menu = new Menu(app)
  app.commands = new Commands(app)
  app.layout = new Layout(events,desktop.layout)
  app.pageTypes = new Map(pageTypes)
  app.groups = new Groups(events,desktop.pages,app.pageTypes)
  app.savedPages = desktop.savedPages?.root ? new Groups({emit(){}},desktop.savedPages,app.pageTypes).serialize() : null
  app.surfaceStates = desktop.surfaceStates || {}
  app.sources = new Map()
  app.viewActions = new Map(Object.entries(config.viewActions))
  app.snapshots = new Snapshots(app,snapshots)
  app.packages = new Packages(app)
  if (!app.groups.views.length) app.groups.open('welcome',app.groups.current,false)
  registerActions(app)
  lifecycle(app)
  app.pages = new Pages(app)
  app.frame = new Workbench(app)
  contributions = createContributions(app)
  extensions = app.extensions = createExtensions(app,contributions)
  for (const warning of warnings) notices.report(warning,'system')
  await app.packages.refresh().catch(notices.report)
  if (capabilities.packagesPaused) notices.info('packageRecovery')
  notices.log('system',{key:'ready'})
  app.commands.refresh()
  document.documentElement.dataset.ready = 'true'
  return Object.freeze({contributions,extensions})
}

export const ready = start()
ready.catch(error => {
  console.error(error)
  const dict = languages[config.fallback]
  const message = dict[error.code] || error.message
  document.getElementById('workbench').replaceChildren(
    h('section','empty',h('h2','',dict.startError),h('p','',message),h('small','',error.detail),button('reload',dict.retry,() => location.reload(),'',true),button('close',dict.quit,exit,'',true)))
  window.rmtClose = exit
})
