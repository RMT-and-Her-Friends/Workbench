import {isolate} from './isolated.js'
import {canSubscribe,updateServiceContracts} from './service-contracts.js'
import {migrateWorkspaceStorage,catalogOrder,toolCatalog} from './workbench-state.js'
import {setUIContributions} from './contributions.js'
import {createWorkbench} from './workbench-sdk.js'
import {createLifecycle} from './lifecycle.js'
import {h,icon} from './dom.js'
import {request,runtimeEvents} from './protocol.js'

// Receipts, background updates and the initial catalog share one revision.
const accept=catalogOrder()
let latest,runtime
const tools=toolCatalog(runtimeEvents,()=>latest)
export async function changePlugin(params){
  const send=()=>request('plugins.setEnabled',params)
  try{return await (runtime?runtime.change(params,send):send())}
  catch(error){throw Object.assign(error,{detail:error.detail||error.message})}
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
  const workspaces=shell.workspaces
  const lifecycle=createLifecycle(workspaces,{notify})
  const surfaces=new Map(),commandListeners=new Set()

  const send=message=>window.rmtPost('surface:'+JSON.stringify(message))
  window.rmtSurfaceMessage=(key,data)=>surfaces.get(key)?.(data)
  const platform={
    isolate,lifecycle,
    commandsChanged:()=>{for(const fn of commandListeners)fn()},
    serviceCatalog:(consumer,signal)=>request('services.list',consumer,signal),
    callService:(args,signal)=>request('services.call',args,signal),
    canSubscribe,
    watchService(topic,listener,signal){
      runtimeEvents.addEventListener('services.event.'+topic,({detail,providerStamp,providerActivation})=>listener(detail,providerStamp,providerActivation),{signal})
    },
    context({name,stamp,activationId,manifest,html,signal,own,require,available}){
      const nodes=new Set()
      function mount(slot,el){
        if(!available()||!manifest.views?.includes(slot))throw new Error('未声明视图 '+slot)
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
          const title=String(manifest.workspace?.title||name)
          const order=Number(manifest.workspace?.order??100)
          if(shell.mountWorkspace){
            const activate=shell.mountWorkspace({name,title,order,frame,own})
            if(typeof activate!=='function')throw Error('工作台未返回工作区激活函数')
            return activate
          }
          // A slot-only shell can show all workspaces without navigation.
          const parent=shell.slots?.workspace
          if(!parent)throw Error('当前工作台没有工作区挂载点')
          parent.append(frame)
          return ()=>frame.focus()
        },
        hooks(api){
          require('workspace')
          if(workspaces.has(name))throw Error('重复注册工作区')
          workspaces.set(name,api)
          own(()=>workspaces.delete(name))
        },
        journal(op,arg){
          require('workspace')
          if(!['related','forItem','toggle'].includes(op))throw Error('未知日志操作')
          if(op==='toggle')return shell.commands.execute('journal.toggle')
          shell.journal?.[op]?.(arg,name)
        },
        openManager(){require('workspace');shell.openManager?.()},
        closeAgain(){require('workspace');window.rmtRequestClose?.()},
        catalog(fn){
          require('tools.catalog')
          return tools.subscribe(detail=>{if(available())fn(detail)},signal)
        },
        async tools(method,params){
          require('tools.catalog')
          if(method==='tools.catalog')return tools.read(signal)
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
          const handle=()=>{if(available())fn(ids())}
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
        return request(method,{caller:name,stamp,callerActivation:activationId,project})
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
              if(!available()||e.defaultPrevented||e.repeat||e.isComposing||document.body.inert||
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
            const result=await request('process.output',{caller:name,stamp,callerActivation:activationId,id,step,offset})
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
              if(!available())return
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
    async load(name,stamp,signal){
      const mod=await request('plugins.frontend',{name,stamp},signal)
      signal.throwIfAborted()
      if(mod.storageMigration){
        try{migrateWorkspaceStorage(localStorage,name,mod.storageMigration)}
        catch{notify('旧工作区设置暂未迁移，请检查本地存储。')}
      }
      return mod
    }})
  runtimeEvents.addEventListener('catalog',({detail})=>sdk.sync(window.rmtRecovery?[]:detail.plugins))
  window.addEventListener('pagehide',()=>sdk.dispose(),{once:true})
  window.rmtTaskControl=(id,revision,action)=>{
    const target=tasks.snapshot().active.find(t=>t.id===id&&t.revision===revision)
    if(target&&!target.native&&!target.external&&['pause','resume','stop'].includes(action))tasks.control(target,action)
  }
  window.rmtShowTasks=id=>sdk.has('tasks.open')?sdk.execute('tasks.open',id):notify('请先启用提供任务详情的插件。')
  runtime=sdk
  return {...sdk,lifecycle,
    restart:ticket=>lifecycle.change([...workspaces.keys()],()=>request('updates.restart',{ticket,confirmed:true})),
    close:options=>lifecycle.close({post:message=>window.rmtPost(message),exit:()=>window.rmtPost('close'),...options})}
}
