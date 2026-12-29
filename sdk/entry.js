// Frame-local SDK. Layout modules receive ctx, never the activation port.
import {createCommands} from './platform/commands.js'
import {setUIContributions} from './platform/contributions.js'
import {connectWorkspace} from './workspace.js'
import * as api from './frame-api.js'

// Registration establishes the activation contract. Cold data reads can then
// run independently, with any declared dependencies and the same lifetime.
export function workspaceStartup(signal,permissions,report){
  const pending=new Map()
  let active=false,toolsReady=false,paused=false
  signal.addEventListener('abort',()=>pending.clear(),{once:true})
  function run(){
    if(!active||paused||signal.aborted)return
    for(const [fn,tools] of pending){
      if(tools&&!toolsReady)continue
      pending.delete(fn)
      Promise.resolve().then(()=>{
        if(signal.aborted)return
        if(paused){pending.set(fn,tools);return}
        return fn(signal)
      }).catch(error=>{if(!signal.aborted)report(error)})
    }
  }
  return {
    initialize(fn,{tools=false}={}){
      if(active||typeof fn!=='function')throw Error('请在激活时注册工作区初始化函数。')
      if(tools&&!permissions.includes('tools.catalog'))throw Error('初始化需要声明 tools.catalog。')
      signal.throwIfAborted()
      pending.set(fn,tools)
    },
    activate(){active=true;run()},
    catalog(){toolsReady=true;run()},
    pause(value){paused=value;run()}
  }
}

// The shell can deliver a task action before WebView2 has transferred focus
// or laid out this frame. Keep only the latest target for this activation.
export function workspaceFocus(win,signal){
  let pending
  const layout=new win.ResizeObserver(apply)
  function cancel(){
    pending=undefined
    layout.disconnect()
  }
  function apply(){
    if(!pending)return
    const {node,block}=pending
    if(!node.isConnected)return cancel()
    if(!win.document.hasFocus())return
    if(!node.getClientRects().length){
      layout.observe(node)
      return
    }
    cancel()
    node.focus({preventScroll:true})
    node.scrollIntoView({block})
  }
  win.addEventListener('focus',apply,{signal})
  win.addEventListener('blur',cancel,{signal})
  for(const type of ['pointerdown','keydown'])win.addEventListener(type,cancel,{signal,capture:true})
  signal.addEventListener('abort',cancel,{once:true})
  return {
    reveal(node,{block='nearest'}={}){
      cancel()
      if(signal.aborted)return
      pending={node,block}
      apply()
    },
    cancel
  }
}

export function start(ctx,manifest,call,register,callback,drainWrites){
  api.connect(ctx,manifest,call)
  const focus=workspaceFocus(window,ctx.signal)
  const startup=workspaceStartup(ctx.signal,manifest.permissions,error=>ctx.notify(error?.detail||error?.message||String(error)))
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
    initialize:startup.initialize,
    uuid:()=>crypto.randomUUID(),commands,events,request:api.request,listen:api.listen,
    get hooks(){return hooks},
    isClosing:()=>closing||ctx.signal.aborted,
    clipboard:{writeText:text=>call('clipboard',text)},
    journal:{toggle:()=>call('journal','toggle'),related:id=>call('journal','related',id),forItem:id=>call('journal','forItem',id)},
    register(value){
      hooks=value
      const cb=callback(async(key,args)=>{
        if(key==='guardExit')return !!(await hooks.guardExit(()=>call('retryClose')))
        if(key==='stop'||key==='resume'){
          closing=key==='stop'
          if(closing)focus.cancel()
          startup.pause(closing)
        }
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
  api.listen(api.runtimeEvents,'catalog',({detail})=>{
    setUIContributions(detail.plugins)
    startup.catalog()
  })
  commands.listen(area=>({overlay:ctx.workspace.overlayOpen?.(),...hooks.commandState?.(area)}))
  return {receiveCatalog:api.publishCatalog,activate:startup.activate,focus}
}
