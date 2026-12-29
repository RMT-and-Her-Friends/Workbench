import {isolate} from './isolated.js'
import {canSubscribe,updateServiceContracts} from './service-contracts.js'
import {migrateWorkspaceStorage,catalogOrder} from './workbench-state.js'
import {setUIContributions} from './contributions.js'
import {createWorkbench} from './workbench-sdk.js'
import {h,icon} from './dom.js'
import {request,runtimeEvents} from './protocol.js'

// Receipts, background updates and the initial catalog share one revision.
const accept=catalogOrder()
let latest,workspaces
export async function changePlugin(params){
  if(!params.enabled){
    try{await workspaces.get(params.name)?.prepareDisable?.()}
    catch(error){throw Object.assign(error,{detail:error.detail||error.message})}
  }
  return request('plugins.setEnabled',params)
}
export function publishCatalog(detail){
  if(!accept(detail.catalogRevision))return
  latest=detail
  updateServiceContracts(detail.plugins)
  setUIContributions(detail.plugins)
  runtimeEvents.dispatchEvent(new CustomEvent('catalog',{detail}))
}
runtimeEvents.addEventListener('tools.changed',({detail})=>publishCatalog(detail))

export function initPlugins(tasks,notify,uuid,shell){
  try{migrateWorkspaceStorage(localStorage)}catch{notify('旧工作区设置暂未迁移，请检查本地存储。')}
  workspaces=shell.workspaces
  const surfaces=new Map(),commandListeners=new Set()
  const desk=workspaceDeck(shell)

  const send=message=>window.rmtPost('surface:'+JSON.stringify(message))
  window.rmtSurfaceMessage=(key,data)=>surfaces.get(key)?.(data)
  const platform={
    isolate,
    commandsChanged:()=>{for(const fn of commandListeners)fn()},
    serviceCatalog:()=>request('services.list'),
    callService:(args,signal)=>request('services.call',args,signal),
    canSubscribe,
    watchService(topic,listener,signal){
      runtimeEvents.addEventListener('services.event.'+topic,({detail})=>listener(detail),{signal})
    },
    context({name,stamp,manifest,html,signal,own,require}){
      const nodes=new Set()
      function mount(slot,el){
        if(signal.aborted||!manifest.views?.includes(slot))throw new Error('未声明视图 '+slot)
        const anchor=document.querySelector('template[data-slot="'+CSS.escape(slot)+'"]')
        const parent=Object.hasOwn(shell.slots??{},slot)&&shell.slots[slot]
        if(parent instanceof Element)parent.append(el)
        else if(anchor)anchor.before(el)
        else if(slot==='dialog'&&el.tagName==='DIALOG')document.body.append(el)
        else throw new Error('未知视图 '+slot)
        nodes.add(el)
        return ()=>{nodes.delete(el);el.remove()}
      }
      own(()=>{
        for(const el of nodes){if(el.open)el.close?.();el.remove()}
        nodes.clear()
      })
      const workspace={
        mount(frame){
          require('workspace')
          return desk.add(name,manifest.workspace,frame,own)
        },
        hooks(api){
          require('workspace')
          if(workspaces.has(name))throw Error('重复注册工作区')
          workspaces.set(name,api)
          own(()=>workspaces.delete(name))
        },
        journal(op,arg){
          require('workspace')
          if(!['related','forMacro','toggle'].includes(op))throw Error('未知日志操作')
          if(op==='toggle')return shell.commands.execute('journal.toggle')
          shell.journal?.[op]?.(arg)
        },
        openManager(){require('workspace');desk.home();document.querySelector('[data-role=updates]')?.click()},
        closeAgain(){require('workspace');window.rmtRequestClose?.()},
        catalog(fn){
          require('tools.catalog')
          runtimeEvents.addEventListener('catalog',({detail})=>fn(detail),{signal})
          return latest
        },
        async tools(method,params){
          require('tools.catalog')
          if(method==='tools.catalog')return latest
          if(method==='tools.sessionPreview')return request(method,params)
          require('tools.manage')
          if(!['plugins.refresh','tools.policy'].includes(method))throw Error('未声明工具操作')
          const data=await request(method,params)
          publishCatalog(data)
          return data
        },
        copy(text){
          require('clipboard.write')
          if(!navigator.userActivation.isActive)throw Error('请点击复制按钮')
          return navigator.clipboard.writeText(String(text))
        },
        commands(fn){
          const ids=()=>manifest.calls?.filter(id=>sdk.has(id))??[]
          const handle=()=>fn(ids())
          commandListeners.add(handle)
          own(()=>commandListeners.delete(handle))
          return ids()
        }
      }
      const prefix='workbench.plugin.'+name.length+':'+name+'.'
      function store(permission){
        const path=key=>prefix+permission+'.'+key
        return {
          get(key){
            require(permission)
            try{return JSON.parse(localStorage.getItem(path(key)))}catch{return null}
          },
          set(key,value){require(permission);localStorage.setItem(path(key),JSON.stringify(value))},
          delete(key){require(permission);localStorage.removeItem(path(key))}
        }
      }
      let created=false
      const processCall=(method,project)=>{
        require('process.run')
        return request(method,{caller:name,stamp,project})
      }
      return {notify,workspace,views:{h,icon,mount},
        navigation:shell.navigation?Object.freeze({
          open(target){require('workspace');return shell.navigation.open(name,target)},
          reveal(target){require('workspace');return shell.navigation.reveal?.(name,target)}
        }):undefined,
        shortcuts:{
          bind(chord,run){
            require('workspace')
            if(!manifest.shortcuts?.includes(chord)||typeof run!=='function'||
               !/^(?:Ctrl|Meta|Alt)\+(?:Shift\+)?(?:Key[A-Z]|Digit[0-9]|Enter)$/.test(chord))
              throw Error('未声明或无效的工作区快捷键')
            const fn=e=>{
              if(e.defaultPrevented||e.repeat||e.isComposing||document.body.inert||
                e.target?.closest?.('dialog,input,textarea,select,[contenteditable]'))return
              const actual=[e.ctrlKey&&'Ctrl',e.metaKey&&'Meta',e.altKey&&'Alt',e.shiftKey&&'Shift',e.code].filter(Boolean).join('+')
              if(actual===chord){e.preventDefault();run()}
            }
            document.addEventListener('keydown',fn,{signal})
            return ()=>document.removeEventListener('keydown',fn)
          }
        },
        process:{
          projects:()=>processCall('process.projects'),run:project=>processCall('process.run',project),
          async output(id,step,offset=0){
            require('process.run')
            const result=await request('process.output',{caller:name,stamp,id,step,offset})
            return {offset:result.offset,bytes:Uint8Array.from(atob(result.data),c=>c.charCodeAt(0))}
          }
        },
        configuration:store('configuration'),storage:store('storage'),
        windows:{
          taskPreferences(data){
            require('windows.overlay')
            require('tasks.summary')
            if(manifest.window?.feed!=='tasks.summary')throw Error('未声明任务摘要窗口')
            send({op:'taskPreferences',stamp,data})
            if(!created){
              created=true
              own(()=>send({op:'taskPreferences',stamp,data:{canOpen:false}}))
            }
          },
          showMain(){require('windows.overlay');send({op:'showMain'})},
          create(onMessage){
            require('windows.overlay')
            if(!html||created)throw new Error('请声明一个独立窗口')
            created=true
            const key=uuid()
            surfaces.set(key,data=>{
              if(data?.error)return notify(name+' 无法创建桌面窗口。')
              try{onMessage(data)}catch(e){notify(e.message)}
            })
            own(()=>{surfaces.delete(key);send({op:'dispose',key})})
            send({op:'create',key,html,options:manifest.window})
            return {render(data){require('windows.overlay');send({op:'render',key,data})}}
          }
        }}
    }
  }
  const sdk=createWorkbench({tasks,platform,report:e=>notify(e.message),
    load:(name,stamp)=>request('plugins.frontend',{name,stamp})})
  runtimeEvents.addEventListener('catalog',({detail})=>sdk.sync(window.rmtRecovery?[]:detail.plugins))
  window.addEventListener('pagehide',()=>sdk.dispose(),{once:true})
  window.rmtTaskControl=(id,revision,action)=>{
    const target=tasks.snapshot().active.find(t=>t.id===id&&t.revision===revision)
    if(target&&!target.native&&!target.external&&['pause','resume','stop'].includes(action))tasks.control(target,action)
  }
  window.rmtShowTasks=id=>sdk.has('tasks.open')?sdk.execute('tasks.open',id):notify('请先启用提供任务详情的插件。')
  return sdk
}

// A replacement shell can supply its own slots. Every workspace gets one
// opaque document. Navigation never imports a plugin or reads its DOM.
function workspaceDeck(shell){
  const items=new Map()
  let nav,active,chosen=false
  function select(name,user=true){
    if(user)chosen=true
    active=name
    for(const [key,item] of items){
      item.frame.hidden=key!==name
      item.button.ariaPressed=String(key===name)
    }
    if(nav)nav.firstChild.ariaPressed=String(!name)
    document.body.classList.toggle('workspace-active',!!name)
    if(user&&name){
      const frame=items.get(name)?.frame
      frame?.focus()
      frame?.contentWindow?.focus()
    }
  }
  const home=()=>select(null)
  function add(name,options,frame,own){
    if(!nav){
      nav=h('div','workspace-tabs')
      const back=h('button','','工作台')
      back.onclick=home
      nav.append(back)
      const slot=shell.slots?.tabs??document.querySelector('header .drag')
      if(shell.slots?.tabs)slot.append(nav)
      else if(slot)slot.before(nav)
      else document.body.prepend(nav)
    }
    const button=h('button','',String(options?.title||name))
    button.dataset.workspace=name
    button.onclick=()=>select(name)
    frame.className='workspace-frame'
    frame.dataset.workspace=name
    if(!shell.slots?.workspace&&!document.querySelector('header.top')){
      frame.style.cssText='width:100%;height:74vh;border:0'
    }
    items.set(name,{button,frame,order:Number(options?.order??100)})
    const ordered=[...items.entries()].sort((a,b)=>a[1].order-b[1].order)
    for(const [,entry] of ordered)nav.append(entry.button)
    ;(shell.slots?.workspace??document.body).append(frame)
    select(chosen?active:ordered[0][0],false)
    own(()=>{
      items.delete(name)
      button.remove()
      if(active===name){chosen=false;select(items.keys().next().value,false)}
      if(!items.size){nav.remove();nav=null;chosen=false}
    })
    return ()=>select(name)
  }
  return {add,home}
}
