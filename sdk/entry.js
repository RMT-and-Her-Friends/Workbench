// SDK workspace view. Loaded inside the plugin frame before its module graph.
import * as controls from '../ui/controls.js'
import * as tools from '../ui/tools.js'
import * as panels from '../ui/views/sidebars.js'
import {createCommands} from '../ui/commands.js'
import {setUIContributions} from '../ui/contributions.js'
import {security} from '../ui/security.js'
import {sessionButton} from '../ui/session-view.js'
import {help,scoped} from '../ui/source-policy.js'
import {connectWorkspace} from './workspace.js'
import * as api from './frame-api.js'

export function start(ctx,manifest,call,register,callback,drainWrites){
  api.connect(ctx,manifest,call)
  const {role}=controls
  let hooks={},closing=false,previous
  const commands=createCommands()
  const events={
    addEventListener(topic,fn,options){
      const [id,event]=topic.split('.')
      const version=manifest.requiresServices?.[id]??manifest.uses?.[id]
      if(version&&event&&!subscribed.has(topic)){
        subscribed.add(topic)
        ctx.services.subscribe(id,version,event,detail=>api.runtimeEvents.dispatchEvent(new CustomEvent(topic,{detail})))
      }
      api.listen(api.runtimeEvents,topic,fn,options)
    },
    removeEventListener:(...args)=>api.runtimeEvents.removeEventListener(...args),
    dispatchEvent:e=>api.runtimeEvents.dispatchEvent(e)
  }
  const subscribed=new Set()
  function collapse(hidden){
    document.body.classList.toggle('collapsed',hidden)
    const button=role('sidebar-toggle')
    button.ariaExpanded=String(!hidden)
    button.title=button.ariaLabel=hidden?'展开侧栏':'收起侧栏'
    hooks.resize?.()
  }
  function index(){
    if(!hooks.macros)return
    const data=hooks.macros()
    const next=JSON.stringify(data)
    if(next!==previous){previous=next;call('index',data).catch(ctx.notify)}
  }
  ctx.workspace={
    uuid:()=>crypto.randomUUID(),commands,events,request:api.request,listen:api.listen,
    collapse,isClosing:()=>closing||ctx.signal.aborted,
    journal:{related:id=>call('journal','related',id),forMacro:id=>call('journal','forMacro',id)},
    register(value){
      hooks=value
      const cb=callback(async(key,args)=>{
        if(key==='guardExit')return !!hooks.guardExit(()=>call('retryClose'))
        if(key==='stop')closing=true
        if(key==='resume')closing=false
        const result=await hooks[key](...args)
        if(['prepareDisable','flush','saved'].includes(key))await drainWrites()
        index()
        return result
      })
      register(call('hooks',Object.keys(hooks),cb))
      if(hooks.macros){
        const watcher=new MutationObserver(index)
        watcher.observe(document.body,{childList:true,subtree:true})
        ctx.onDispose(()=>watcher.disconnect())
      }
    }
  }
  globalThis.workspaceClipboard={writeText:text=>call('clipboard',text)}
  const bind=()=>connectWorkspace({...controls,...tools,...panels,...api,security,sessionButton,help,scoped,contextFor:()=>ctx})
  bind()
  api.runtimeEvents.addEventListener('catalog',({detail})=>{
    setUIContributions(detail.plugins)
    tools.initTools(detail)
    bind()
  })
  commands.bind('sidebar.toggle',role('sidebar-toggle'),()=>collapse(!document.body.classList.contains('collapsed')))
  commands.bind('journal.toggle',role('journal-toggle'),()=>call('journal','toggle'))
  commands.register('side.close',panels.dismissOverlay)
  commands.listen(area=>({overlay:panels.overlayOpen(),...hooks.commandState?.(area)}))
  // Inactive tabs have a zero-sized viewport until the first selection.
  function initialLayout(){
    if(!innerWidth)return
    removeEventListener('resize',initialLayout)
    collapse(innerWidth<800)
    panels.refreshLayout()
    hooks.resize?.()
  }
  addEventListener('resize',initialLayout,{signal:ctx.signal})
  initialLayout()
  for(const key of ['updates','plugin-packages','home-install'])role(key).onclick=api.openPluginUpdates
  const open=security()
  for(const el of document.querySelectorAll('[data-role=security],[data-role=tool-security]'))el.onclick=()=>hooks.security?hooks.security():open()
  panels.refreshLayout()
  return api.publishCatalog
}
