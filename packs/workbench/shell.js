import {workspaceDeck} from './views/workspaces.js'
import {workbenchKeys} from './ui-keymap.js'
import {mountWindow} from './views/window.js'
import {find,role,detail,notify,confirmAction} from './ui-controls.js'
import {request,runtimeEvents,exit} from '../../sdk/platform/protocol.js'
import {initPlugins,startCatalog} from '../../sdk/platform/plugin-runtime.js'
import {taskService} from '../../sdk/platform/task-runtime.js'
import {initUpdates} from './updates.js'
import {initTools} from './ui-tools.js'
import {initJournal} from './journal.js'
import {initExtensions} from './views/extensions.js'
import {dismissOverlay,overlayOpen,refreshLayout} from './ui-sidebars.js'
import {createCommands} from '../../sdk/platform/commands.js'
import {security} from './ui-security.js'

mountWindow(find('header'),()=>notify('窗口操作失败，请重试。'))
// Opaque workspaces inherit the selected scheme via prefers-color-scheme.
const theme=role('theme')
function setTheme(light){
  document.documentElement.classList.toggle('light',light)
  theme.textContent=light?'深色':'浅色'
  theme.title=theme.ariaLabel='切换为'+theme.textContent+'主题'
}
try{setTheme(localStorage.getItem('workbench.theme')==='light')}catch{}
theme.onclick=()=>{
  const light=!document.documentElement.classList.contains('light')
  setTheme(light)
  try{localStorage.setItem('workbench.theme',light?'light':'dark')}catch{}
}
const commands=createCommands(), workspaces=new Map()
const all=()=>[...workspaces.values()]
const sidebar=role('sidebar-toggle')
function uuid(){
  const bytes=crypto.getRandomValues(new Uint8Array(16))
  bytes[6]=(bytes[6]&15)|64
  bytes[8]=(bytes[8]&63)|128
  return [...bytes].map((n,i)=>([4,6,8,10].includes(i)?'-':'')+n.toString(16).padStart(2,'0')).join('')
}
function resize(){for(const w of all())w.resize?.()}
function collapse(hidden){
  document.body.classList.toggle('collapsed',hidden)
  sidebar.ariaExpanded=String(!hidden)
  sidebar.ariaLabel=sidebar.title=hidden?'展开侧栏':'收起侧栏'
  resize()
}
function suspend(){
  const resumes=all().map(w=>[w,w.suspend?.()]).filter(([,resume])=>resume)
  if(resumes.length)return ()=>{
    for(const [w,resume] of resumes)if(all().includes(w))resume()
    resize()
  }
}
async function review(name,{includeServices=true}={}){
  const result={running:[],items:[],summaries:[],reports:[],services:[]}
  if(includeServices){
    const providers=await request('services.list',{reviewPlugin:name}).catch(()=>null)
    if(!providers)return null
    for(const {plugin,name:id,version,health,drain} of providers){
      if(plugin!==name||!drain&&!Array.isArray(health?.tasks))continue
      result.services.push({id,version,instance:health.instance,calls:health.calls??0,tasks:health.tasks??[],drain})
    }
    result.services.sort((a,b)=>a.id.localeCompare(b.id))
  }
  for(const [owner,w] of workspaces){
    if(!w.review)continue
    const impact=await w.review(name)
    if(!impact||!Array.isArray(impact.running??[])||!Array.isArray(impact.items??[]))return null
    result.running.push(...impact.running??[])
    result.items.push(...impact.items??[])
    if(impact.summary)result.summaries.push(impact.summary)
    if(impact.report)result.reports.push({owner,report:impact.report})
  }
  return result
}
const journal=initJournal({commands,workspaces})
const views=initExtensions({suspend,resize,commands})
commands.bind('sidebar.toggle',sidebar,()=>collapse(!document.body.classList.contains('collapsed')))
commands.register('side.close',dismissOverlay)
commands.setKeymap(workbenchKeys())
commands.listen(area=>Object.assign({overlay:overlayOpen()},...all().map(w=>w.commandState?.(area))))
role('home-install').onclick=()=>role('updates').click()
const openSecurity=security()
document.addEventListener('click',e=>{
  if(e.target.closest('[data-role=security],[data-role=tool-security]')){
    const provider=all().find(w=>w.security)
    if(provider)provider.security()
    else openSecurity()
  }
})
const pendingStops=new Set()
let stopNotice
runtimeEvents.addEventListener('services.priorityStop',({detail:{plugin,service,status}})=>{
  const name=plugin+' / '+service
  if(status==='received')pendingStops.delete(name)
  else pendingStops.add(name)
  clearTimeout(stopNotice)
  stopNotice=setTimeout(()=>{
    if(pendingStops.size)notify('优先停止未确认，请核对任务与设备状态：'+[...pendingStops].join('、'))
    pendingStops.clear()
  },120)
})
runtimeEvents.addEventListener('tasks.error',e=>notify(detail(e.detail)))
runtimeEvents.addEventListener('catalog',e=>{initTools(e.detail)})
const plugins=initPlugins(taskService,notify,uuid,{...workspaceDeck(),commands,workspaces,journal,collapse,refreshLayout,isClosing:()=>plugins.lifecycle.closing})
initUpdates({pluginsRuntime:plugins,review,notify,
  checkTools:(owner,name)=>workspaces.get(owner)?.checkTools?.(name),
  restart:plugins.restart
})

window.rmtClose=window.rmtRequestClose=()=>plugins.close({
  stopViews:()=>views.stop(),
  unsaved(failure){
    find('dialog[open]')?.close()
    confirmAction({title:failure||'部分内容未能保存',
      description:failure?'可以取消并重试删除。仍然退出会丢失未保存的修改。':'退出会丢失未保存的修改。可以取消并检查本地存储空间。',
      label:'仍然退出',action:'exit',accept:exit})
  }
})

collapse(window.innerWidth<800)
async function boot(){
  const info=await request('updates.handshake',{api:3,requires:['tools.catalog','sdk.workbench.v1','plugins.execution.v1','plugins.storage.clear.v1','tools.sourcePolicy','tools.callerPolicy.v1','tasks.v1','sdk.workspace.v3','sdk.lifecycle.v1','sdk.serviceRecovery.v1','sdk.commandTargets.v1']})
  if(info?.trial){
    // The host exposes only read-only startup operations on this page.
    // Do not mount workspaces, subscribe to events or start any service.
    const catalog=await request('tools.catalog')
    const status=await request('updates.status')
    if(!Array.isArray(catalog.plugins)||!status.recovery||
       !['sidebar-toggle','updates','software','home-install'].every(name=>typeof role(name)?.onclick==='function')||
       !role('journal-toggle')||!role('updates-frontend'))throw Error('工作台基本入口不完整')
    await request('updates.usable',{revision:catalog.revision})
    return
  }
  if(info?.warning)notify(info.warning)
  const load=startCatalog(notify).then(()=>plugins.ready())
  await Promise.all([load,taskService.refresh()])
  if(info.switching)await plugins.confirmMount()
  document.documentElement.dataset.ready='true'
}
boot().catch(error=>notify(detail(error)))
