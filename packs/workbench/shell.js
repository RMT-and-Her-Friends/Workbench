import {workspaceDeck} from './views/workspaces.js'
import {workbenchKeys} from './keymap.js'
import {mountWindow} from './views/window.js'
import {find,role,detail,notify,confirmAction} from './controls.js'
import {request,runtimeEvents,exit} from '../../sdk/platform/protocol.js'
import {initPlugins,publishCatalog} from '../../sdk/platform/plugin-runtime.js'
import {taskService} from '../../sdk/platform/task-runtime.js'
import {initUpdates} from './updates.js'
import {initTools} from './tools.js'
import {initJournal} from './journal.js'
import {initExtensions} from './views/extensions.js'
import {dismissOverlay,overlayOpen,refreshLayout} from './views/sidebars.js'
import {createCommands} from '../../sdk/platform/commands.js'
import {security} from './security.js'

mountWindow(find('header'),()=>notify('窗口操作失败，请重试。'))
const commands=createCommands(), workspaces=new Map()
const all=()=>[...workspaces.values()]
const sidebar=role('sidebar-toggle')
let closing=false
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
async function review(name){
  const result={running:[],items:[],summaries:[],reports:[]}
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
runtimeEvents.addEventListener('tasks.error',e=>notify(detail(e.detail)))
runtimeEvents.addEventListener('catalog',e=>{initTools(e.detail)})
const plugins=initPlugins(taskService,notify,uuid,{...workspaceDeck(),commands,workspaces,journal,collapse,refreshLayout,isClosing:()=>closing})
initUpdates({pluginsRuntime:plugins,review,notify,
  checkTools:(owner,name)=>workspaces.get(owner)?.checkTools?.(name),
  async restart(ticket){
    if(closing)throw new Error('正在退出工作台。')
    document.activeElement?.blur()
    document.body.inert=true
    try{
      for(const w of all())await w.prepareDisable?.()
      if((await Promise.all(all().map(w=>w.saved?.()))).includes(false))throw new Error('仍有未保存的修改，请保存后再升级。')
      await request('updates.restart',{ticket,confirmed:true})
    }finally{document.body.inert=false}
  }
})

window.rmtClose=window.rmtRequestClose=async()=>{
  if(closing)return
  if((await Promise.all(all().map(w=>w.guardExit?.()))).some(Boolean)){
    window.rmtPost('close:prompt')
    return
  }
  document.activeElement?.blur()
  closing=true
  window.rmtPost('close:pending')
  const dialogs=[...document.querySelectorAll('dialog[open]')].filter(el=>!el.inert)
  function freeze(value){
    document.body.inert=value
    for(const dialog of dialogs)dialog.inert=value
  }
  freeze(true)
  let exiting=false
  try{
    views.stop()
    for(const w of all())if(await w.stop?.()===false)return
    const saved=await Promise.all(all().map(w=>w.flush?.()))
    if(!saved.includes(false)&&!(await Promise.all(all().map(w=>w.saved?.()))).includes(false)){
      exit()
      exiting=true
      return
    }
  }catch(error){notify(detail(error))}
  finally{
    if(!exiting){
      closing=false
      for(const w of all())w.resume?.()
      freeze(false)
      window.rmtPost('close:prompt')
    }
  }
  find('dialog[open]')?.close()
  const failure=(await Promise.all(all().map(w=>w.failure?.()))).find(Boolean)
  confirmAction({title:failure||'部分内容未能保存',
    description:failure?'可以取消并重试删除。仍然退出会丢失未保存的修改。':'退出会丢失未保存的修改。可以取消并检查本地存储空间。',
    label:'仍然退出',action:'exit',accept:exit})
}

collapse(window.innerWidth<800)
async function boot(){
  const info=await request('updates.handshake',{api:3,requires:['tools.catalog','sdk.workbench.v1','tools.sourcePolicy','tasks.v1','sdk.workspace.v3']})
  if(info?.warning)notify(info.warning)
  const load=request('tools.catalog').then(data=>{publishCatalog(data);return plugins.ready()})
  await Promise.all([load,taskService.refresh()])
  document.documentElement.dataset.ready='true'
}
boot().catch(error=>notify(detail(error)))
