// Optional layout for independent workspace plugins. Runs inside their iframe.
import {workbenchKeys} from './ui-keymap.js'
import * as controls from './ui-controls.js'
import * as tools from './ui-tools.js'
import * as panels from './ui-sidebars.js'
import {security} from './ui-security.js'
import {sessionButton} from './workspace-session-view.js'
import {scoped} from './ui-source-policy.js'
import {connectWorkspace,openPluginUpdates} from '../../sdk/workspace.js'

export function setup(ctx,{title}){
  const {role}=controls
  const {workspace}=ctx
  const {commands,journal,events}=workspace
  document.querySelector('.wordmark').textContent=title||ctx.id
  function collapse(hidden){
    document.body.classList.toggle('collapsed',hidden)
    const button=role('sidebar-toggle')
    button.ariaExpanded=String(!hidden)
    button.title=button.ariaLabel=hidden?'展开侧栏':'收起侧栏'
    workspace.hooks.resize?.()
  }
  Object.assign(workspace,{bindKeys:local=>commands.setKeymap(workbenchKeys(local)),collapse,overlayOpen:panels.overlayOpen})
  const bind=()=>connectWorkspace({...controls,...tools,...panels,security,sessionButton,scoped})
  bind()
  events.addEventListener('catalog',({detail})=>{
    tools.initTools(detail)
    bind()
  })
  commands.bind('sidebar.toggle',role('sidebar-toggle'),()=>collapse(!document.body.classList.contains('collapsed')))
  commands.bind('journal.toggle',role('journal-toggle'),journal.toggle)
  commands.register('side.close',panels.dismissOverlay)
  // Inactive tabs have a zero-sized viewport until the first selection.
  function initialLayout(){
    if(!innerWidth)return
    removeEventListener('resize',initialLayout)
    collapse(innerWidth<800)
    panels.refreshLayout()
  }
  addEventListener('resize',initialLayout,{signal:ctx.signal})
  initialLayout()
  for(const key of ['updates','plugin-packages','home-install']){
    const button=role(key)
    if(button)button.onclick=openPluginUpdates
  }
  const open=security()
  for(const el of document.querySelectorAll('[data-role=security],[data-role=tool-security]'))
    el.onclick=()=>workspace.hooks.security?workspace.hooks.security():open()
  panels.refreshLayout()
}
