// Frame-local SDK. Layout modules receive ctx, never the activation port.
import {createCommands} from './platform/commands.js'
import {setUIContributions} from './platform/contributions.js'
import {connectWorkspace} from './workspace.js'
import * as api from './frame-api.js'

export function start(ctx,manifest,call,register,callback,drainWrites){
  api.connect(ctx,manifest,call)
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
  function index(){
    if(!hooks.journalItems)return
    const data=hooks.journalItems()
    const next=JSON.stringify(data)
    if(next!==previous){previous=next;call('index',data).catch(ctx.notify)}
  }
  ctx.workspace={
    uuid:()=>crypto.randomUUID(),commands,events,request:api.request,listen:api.listen,
    get hooks(){return hooks},
    isClosing:()=>closing||ctx.signal.aborted,
    clipboard:{writeText:text=>call('clipboard',text)},
    journal:{toggle:()=>call('journal','toggle'),related:id=>call('journal','related',id),forItem:id=>call('journal','forItem',id)},
    register(value){
      hooks=value
      const cb=callback(async(key,args)=>{
        if(key==='guardExit')return !!(await hooks.guardExit(()=>call('retryClose')))
        if(key==='stop')closing=true
        if(key==='resume')closing=false
        const result=await hooks[key](...args)
        if(['prepareDisable','flush','saved'].includes(key))await drainWrites()
        index()
        return result
      })
      register(call('hooks',Object.keys(hooks),cb))
      if(hooks.journalItems){
        index()
        const watcher=new MutationObserver(index)
        watcher.observe(document.body,{childList:true,subtree:true})
        ctx.onDispose(()=>watcher.disconnect())
      }
    }
  }
  // Supply synchronous storage reads before a plugin imports its own layout.
  const db=ctx.storage
  globalThis.workspaceStorage={
    get length(){return db.keys().length},key:i=>db.keys()[i],
    getItem:key=>db.get(key),setItem:(key,value)=>db.set(key,String(value)),removeItem:key=>db.delete(key)
  }
  globalThis.workspaceClipboard=ctx.workspace.clipboard
  connectWorkspace({...api,contextFor:()=>ctx})
  api.listen(api.runtimeEvents,'catalog',({detail})=>setUIContributions(detail.plugins))
  commands.listen(area=>({overlay:ctx.workspace.overlayOpen?.(),...hooks.commandState?.(area)}))
  return api.publishCatalog
}
