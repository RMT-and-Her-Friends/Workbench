// Runtime for isolated UI plugins. The host supplies platform adapters and
// verified module bytes. No plugin names or executor types belong here.
import {commandDirectory} from './commands.js'
import {dependentWorkspaces} from './lifecycle.js'
import {declaration} from './service-contracts.js'

// A package can be disabled and enabled between two catalog notifications.
// Older hosts expose only the installation stamp.
const sameActivation=(a,b)=>!!a&&!!b&&a.stamp===b.stamp&&a.activationId===b.activationId
const identity=({stamp,activationId})=>Object.freeze(activationId===undefined?{stamp}:{stamp,activationId})

export function createWorkbench({load,platform,tasks,report,activationTimeout=8000}) {
  const live=new Map(),services=new Map(),events=new Map()
  const {entries:commands,register:add,resolve:command,listCommands,invokeCommand}=commandDirectory()
  let queue=Promise.resolve(),catalog=[],closed=false,requested=new Map()
  const starting=new Map()
  const waiting=new Map()
  function currentProvider(service,version,client,reference){
    const selected=client?.serviceBindings?.[service]
    const matches=catalog.filter(p=>{
      if(!p.enabled||p.runtimeService?.provides?.[service]!==version)return false
      const entry=declaration(p.runtimeService,service)
      if(!entry)return false
      const {contract}=entry
      if(!reference)return !contract?.publisher
      return selected&&selected.plugin===p.name&&selected.stamp===p.stamp&&
        contract?.publisher===reference.publisher&&contract.contractId===reference.contractId
    })
    return matches.length===1?matches[0]:undefined
  }
  const guarded=fn=>(...args)=>{
    try{return fn(...args)?.catch?.(report)}catch(error){report(error)}
  }
  function emit(topic,data){
    if(topic==='commands.changed')platform.commandsChanged?.()
    for(const fn of [...events.get(topic)??[]])fn(data)
  }
  function execute(id,...args){
    const item=command(id)
    if(!item)throw new Error('命令不可用 '+id)
    return item.run(...args)
  }
  function menu(slot){
    return listCommands().filter(c=>c.slot===slot).map(({id,label,role,icon,target})=>
      ({id,label,role,icon,target,registration:target.registration,run:()=>invokeCommand(target)}))
  }
  const settingsTarget=name=>[...commands.values()].find(c=>c.available()&&c.owner===name&&c.settings)?.target
  async function start(plugin){
    const {name,stamp,activationId}=plugin
    const client=identity(plugin)
    const caller=activationId===undefined?{caller:name,stamp}:{caller:name,stamp,callerActivation:activationId}
    if(closed||!sameActivation(requested.get(name),client))return
    const controller=new AbortController(),{signal}=controller
    const close=[],availability=new Set()
    let suspended=false,manifest,dependencies,timer
    const subscriptions=new Set()
    const available=()=>!signal.aborted&&!suspended
    const check=()=>{if(!available())throw new Error(name+' 已停用')}
    function suspend(value){
      if(suspended===value)return
      suspended=value
      if(!value)for(const fn of availability)guarded(fn)(false)
      for(const [id,item] of commands)if(item.owner===name)emit('commands.changed',id)
      for(const [id,item] of services)if(item.available===available)emit('services.changed',id)
    }
    function preserve(){
      if(suspended)for(const fn of availability)guarded(fn)(true)
    }
    function own(fn){
      if(typeof fn!=='function')throw new Error('需要清理函数')
      if(signal.aborted)guarded(fn)()
      else close.push(fn)
      return fn
    }
    function dispose(){
      if(signal.aborted)return
      controller.abort()
      for(const fn of close.reverse())guarded(fn)()
      if(live.get(name)?.dispose===dispose)live.delete(name)
    }
    function on(topic,fn){
      check()
      if(!topic.startsWith(name+'.')&&!manifest.listens?.includes(topic))throw new Error('未声明事件 '+topic)
      const listener=guarded(data=>{if(available())return fn(data)})
      if(!events.has(topic))events.set(topic,new Set())
      const listeners=events.get(topic)
      listeners.add(listener)
      return own(()=>{listeners.delete(listener);if(!listeners.size)events.delete(topic)})
    }
    const allowed=id=>manifest.permissions.includes(id)
    const require=id=>{check();if(!allowed(id))throw new Error('未声明权限 '+id)}
    function register(id,run){
      check()
      const meta=manifest.commands?.find(c=>c.id===id)
      if(!meta||commands.has(id)||typeof run!=='function')throw new Error('命令未声明或重复 '+id)
      const release=add(id,run,available,{plugin:name,...client},{...meta,owner:name})
      own(()=>{if(release()&&!suspended)emit('commands.changed',id)})
      emit('commands.changed',id)
    }
    function provide(id,version,api){
      check()
      if(!Number.isInteger(version)||version<1||manifest.provides?.[id]!==version||services.has(id))
        throw new Error('服务未声明或重复 '+id)
      const scoped=Object.fromEntries(Object.entries(api).map(([key,fn])=>[key,(...args)=>{check();return fn(...args)}]))
      services.set(id,{version,api:Object.freeze(scoped),available})
      own(()=>{services.delete(id);if(!suspended)emit('services.changed',id)})
      emit('services.changed',id)
    }
    function get(id,version){
      check()
      if(!Number.isInteger(version)||manifest.uses?.[id]!==version)throw new Error('服务依赖未声明 '+id)
      if(manifest.serviceContracts?.[id])return undefined
      const service=services.get(id)
      return service?.available()&&service.version===version?service.api:undefined
    }
    // A required service belongs to this activation. Do not flush an existing
    // draft into a replacement that happens to advertise the same version.
    const required=new Map()
    function dependency(service,version){
      check()
      if(!Number.isSafeInteger(version)||version<1||dependencies[service]!==version)
        throw new Error('服务依赖未声明 '+service)
    }
    async function discover(service,version){
      dependency(service,version)
      const list=await platform.serviceCatalog({...caller},signal)
      check()
      return resolve(list,service,version)
    }
    async function resolve(list,service,version){
      const candidate=handle(list,service,version)
      if(!candidate||!['declared','rejected'].includes(candidate.registration))return candidate
      // Pin discovery to this package revision. The host joins its handshake
      // and returns a fresh, permission-filtered view of the actual table.
      const verify={service,...candidate.binding}
      const current=await platform.serviceCatalog({...caller,verify},signal)
      check()
      const verified=handle(current,service,version)
      if(verified?.registration!=='verified'||!sameActivation(verified.binding,candidate.binding))
        throw Error(service+' v'+version+' 提供方变化，请重新发现。')
      return verified
    }
    function handle(list,service,version){
      const matches=list.filter(s=>s.name===service&&s.version===version)
      if(matches.length!==1||required.has(service)&&!sameActivation(required.get(service),matches[0]))return undefined
      const {stamp:provider,operations:declared=[],registration='legacy',contractId,publisher,plugin:providerName}=matches[0]
      const reference=manifest.serviceContracts?.[service]
      if(reference){
        const current=currentProvider(service,version,plugin,reference)
        if(!sameActivation(current,matches[0])||current.name!==providerName||
          publisher!==reference.publisher||contractId!==reference.contractId)return undefined
      }else if(publisher)return undefined
      const binding=identity(matches[0])
      const operations=Object.freeze([...declared])
      const toolSources=Object.freeze({...matches[0].toolSources})
      const skillOperations=Object.freeze((matches[0].skillOperations??[]).filter(op=>operations.includes(op)))
      return Object.freeze({
        version,provider,providerName,binding,registration,contractId,publisher,toolSources,operations,supports:operation=>operations.includes(operation),
        skillOperations,
        skills:(op,options)=>skills(service,version,op,options,{...binding,skillOperations}),
        call:(operation,params,options)=>call(service,version,operation,params,options,binding),
        on:(topic,fn)=>subscribe(service,version,topic,fn,binding)
      })
    }
    function target(service,selected){
      const binding=typeof selected==='string'?{stamp:selected}:selected
      const pinned=required.get(service)
      if(pinned&&binding&&!sameActivation(pinned,binding))throw Error('服务已变化，请重新发现。')
      const reference=manifest.serviceContracts?.[service]
      if(!reference)return pinned??binding
      const current=currentProvider(service,dependencies[service],plugin,reference)
      if(!current||pinned&&!sameActivation(current,pinned)||binding&&!sameActivation(current,binding))
        throw Error('服务提供方未选择或已变化，请核对绑定。')
      return identity(current)
    }
    async function skills(service,version,operation,{tools=[],automatic=false}={},selection){
      dependency(service,version)
      check()
      if(!manifest.permissions.includes('skills.catalog')||automatic&&!manifest.permissions.includes('skills.discover'))
        throw Error('未获技能目录或自动发现权限')
      const bound=target(service,selection)
      if(!bound?.activationId||!selection?.skillOperations?.includes(operation))throw Error('该方法未声明技能访问')
      const skillsFor={service,version,operation,stamp:bound.stamp,activationId:bound.activationId,tools,automatic}
      const entries=await platform.serviceCatalog({...caller,skillsFor},signal)
      check()
      if(!Array.isArray(entries))throw Error('技能目录响应无效')
      return entries
    }
    function call(service,version,operation,params,options={},selection){
      dependency(service,version)
      const stop=options.signal?AbortSignal.any([signal,options.signal]):signal
      stop.throwIfAborted()
      const bound=target(service,selection)
      return platform.callService({...caller,service,version,operation,params,timeout:options.timeout,
        ...(options.skills===undefined?{}:{skills:options.skills}),
        expectedProvider:bound?.stamp,expectedActivation:bound?.activationId},stop)
    }
    function subscribe(service,version,topic,fn,selection){
      dependency(service,version)
      if(!/^[a-zA-Z][a-zA-Z0-9_-]*$/.test(topic))throw new Error('无效事件')
      const bound=target(service,selection)
      const permitted=(origin,activation)=>!platform.canSubscribe||
        platform.canSubscribe(service,version,manifest.servicePermissions?.[service],origin,activation,
          manifest.serviceContracts?.[service]??null)
      if(!permitted(bound?.stamp,bound?.activationId))throw new Error('未授权订阅该服务')
      const channel=new AbortController()
      platform.watchService(service+'.'+topic,guarded((data,origin,activation)=>{
        const source=origin??(activation===undefined?bound?.stamp:undefined)
        if(bound&&(source!==bound.stamp||activation!==bound.activationId))return
        if(available()&&permitted(source,activation))return fn(data)
      }),channel.signal)
      return own(()=>channel.abort())
    }
    async function activate(){
      const module=await load(name,stamp,signal,activationId)
      check()
      manifest=module.manifest
      dependencies={...manifest.uses,...manifest.requiresServices}
      const requiredServices=Object.entries(manifest.requiresServices??{})
      const list=requiredServices.length?await platform.serviceCatalog({...caller},signal):[]
      check()
      const resolved=await Promise.all(requiredServices.map(([id,v])=>{
        dependency(id,v)
        return resolve(list,id,v)
      }))
      check()
      for(const [index,[id,v]] of requiredServices.entries()){
        const service=resolved[index]
        const missing=manifest.requiredOperations?.[id]?.filter(op=>!service?.supports(op))
        if(!service||missing?.length){
          waiting.set(name,{...client,requires:manifest.requiresServices,contracts:manifest.serviceContracts,
            incomplete:service&&{id,...service.binding}})
          if(!service&&manifest.serviceContracts?.[id])throw Error('请在插件管理中核对 '+id+' v'+v+' 的提供方选择。')
          if(!service)throw new Error('请安装并启用 '+id+' v'+v)
          throw new Error(id+' v'+v+' 缺少已授权的必需方法 '+missing.join('、'))
        }
        required.set(id,service.binding)
      }
      const ctx={id:name,signal,available,onAvailability:fn=>availability.add(fn),onDispose:own,subscriptions:{add:own},
        commands:{register,execute:(id,...args)=>{
          check()
          if(commands.get(id)?.owner!==name&&!manifest.calls?.includes(id))throw new Error('未声明命令调用 '+id)
          return execute(id,...args)
        },has:id=>available()&&!!command(id),menu:slot=>{
          check()
          if(!manifest.menus?.includes(slot))throw new Error('未声明菜单 '+slot)
          return menu(slot).map(item=>({...item,run:()=>{check();return item.run()}}))
        }},
        services:{provide,get,discover,call,subscribe,skills},
        events:{on,emit:(topic,data)=>{
          check()
          if(!topic.startsWith(name+'.'))throw new Error('事件必须使用插件命名空间')
          emit(topic,data)
        }},
        ...platform.context({name,stamp,activationId,manifest,html:module.html,stores:module.stores,signal,own,require,available})}
      const detail=allowed('tasks.read')||allowed('tasks.own')||allowed('tasks.service')
      const readable=detail||allowed('tasks.summary')
      const binding=required.get(manifest.taskService)
      if(allowed('tasks.service')&&!binding?.activationId)throw Error('任务服务未绑定')
      const identity={...caller,providerActivation:binding?.activationId}
      if(allowed('tasks.read')&&allowed('tasks.provide'))identity.required=Object.fromEntries(
        [...required].map(([id,info])=>[id,info.activationId]))
      const channel=(readable||allowed('tasks.provide'))&&tasks.connect
        ?await tasks.connect(identity,signal,readable):tasks
      check()
      if((allowed('tasks.own')||allowed('tasks.service'))&&channel===tasks)throw Error('宿主不支持任务范围核验')
      if(readable){
        const read=snapshot=>detail?snapshot:summaries(snapshot,allowed('tasks.control'))
        ctx.tasks={snapshot:()=>{check();return read(channel.snapshot())},
          sources:()=>{check();return channel.sources()},
          subscribe:fn=>{
            check()
            const listener=guarded(fn)
            const release=channel.subscribe(data=>{if(available())listener(read(data))})
            const unsubscribe=()=>{if(subscriptions.delete(unsubscribe))release()}
            subscriptions.add(unsubscribe)
            return own(unsubscribe)
          },
          control:(record,action)=>{
            require('tasks.control')
            const target=channel.snapshot().active.find(t=>t.id===record.id&&t.source===record.source&&(t.revision===record.revision||action==='stop'&&t.canStop&&(t.external||t.native)))
            if(!target||!['pause','resume','stop'].includes(action))return false
            return channel.control(target,action)
          }}
        if(detail)ctx.tasks.refresh=()=>{check();return channel.refresh()}
        if(allowed('tasks.read')){
          ctx.tasks.acknowledge=record=>{require('tasks.control');return channel.acknowledge(record)}
          if(allowed('tasks.render')){
            for(const key of ['actions','attributes','prompt','toolbar'])
              ctx.tasks[key]=(...args)=>{require('tasks.render');return channel[key](...args)}
          }
        }
      }
      if(allowed('tasks.service')||allowed('tasks.read')&&allowed('tasks.provide')){
        ctx.tasks.present=(source,adapter)=>{
          check()
          if(source!==manifest.taskSource)throw new Error('未声明任务来源 '+source)
          const view=channel.present(source,adapter)
          own(()=>view.dispose())
          return view
        }
      }
      if(allowed('tasks.provide')){
        ctx.tasks??={}
        ctx.tasks.register=(source,adapter)=>{
          require('tasks.provide')
          if(source!==manifest.taskSource)throw new Error('未声明任务来源 '+source)
          const provider=channel.register(source,adapter)
          own(()=>{provider.dispose();return platform.releaseSource?.(source)})
          return provider
        }
      }
      await platform.isolate(ctx,module)
      check()
      waiting.delete(name)
      live.set(name,{...client,dispose,suspend,preserve,subscriptions,requires:manifest.requiresServices,contracts:manifest.serviceContracts,required})
    }
    starting.set(name,{...client,dispose})
    try{
      // One deadline covers module loading, discovery and isolate startup.
      const deadline=new Promise((_,reject)=>{
        timer=setTimeout(()=>reject(Error('激活超时')),activationTimeout)
        signal.addEventListener('abort',()=>reject(Error('已取消激活')),{once:true})
      })
      await Promise.race([activate(),deadline])
    }catch(error){
      dispose()
      if(!closed&&sameActivation(requested.get(name),client))report(Error(name+' 启动失败，'+error.message))
    }finally{
      clearTimeout(timer)
      starting.delete(name)
    }
  }
  // All ordinary unmounts pass through the same save/veto boundary. Page
  // destruction and partial activations are terminal cleanups, not reloads.
  function unmount(names,commit,removed){
    const run=async()=>{
      const result=await commit?.()
      for(const name of names){
        const item=live.get(name)
        if(item&&name!==removed)waiting.set(name,{...identity(item),requires:item.requires,contracts:item.contracts})
        item?.dispose()
      }
      return result
    }
    return platform.lifecycle?platform.lifecycle.change(names,run):run()
  }
  function change(params,commit){
    // Run after activation, before a reload notification can dispose a frame.
    // A failed save must leave the graph usable for a subsequent retry.
    const result=queue.then(async()=>{
      if(params.enabled)return commit()
      const target=catalog.find(p=>p.name===params.name&&p.enabled)
      if(!target||target.stamp!==params.stamp)throw Error('插件内容已变化，请刷新后重试。')
      return unmount(dependentWorkspaces(live,target),commit,target.name)
    })
    queue=result.catch(()=>{})
    return result
  }
  function sync(list){
    if(closed)return queue
    const wanted=new Map(list.filter(p=>p.enabled&&p.frontend).map(p=>[p.name,p]))
    requested=wanted
    for(const [id,item] of starting)if(!sameActivation(wanted.get(id),item))item.dispose()
    for(const [id,item] of live)if(!sameActivation(wanted.get(id),item))item.suspend(true)
    queue=queue.then(()=>{if(!closed&&requested===wanted)return reconcile(list,wanted)})
    return queue
  }
  async function reconcile(list,wanted){
    catalog=list
    for(const [id,item] of waiting)if(!sameActivation(wanted.get(id),item))waiting.delete(id)
    for(const [id,item] of live)item.suspend(!sameActivation(wanted.get(id),item))
    for(const [id,item] of live){
      if(requested!==wanted||closed)return
      const removed=!sameActivation(wanted.get(id),item)
      const changed=Object.entries(item.requires??{}).some(([service,v])=>{
        const provider=currentProvider(service,v,wanted.get(id),item.contracts?.[service])
        return !sameActivation(provider,item.required.get(service))
      })
      if(!removed&&!changed)continue
      try{await unmount([id],null,removed?id:undefined)}
      catch(error){
        if(removed)item.preserve()
        const why=removed?'已失效，已保留工作区供本地恢复。':' 的依赖已变化，已保留工作区。'
        report(Error(id+why+error.message))
      }
    }
    if(requested!==wanted||closed)return
    const pending=[...wanted.values()].filter(plugin=>{
      if(live.has(plugin.name))return false
      const blocked=waiting.get(plugin.name)
      return !blocked||Object.entries(blocked.requires).every(([id,v])=>{
        const provider=currentProvider(id,v,plugin,blocked.contracts?.[id])
        return provider&&!(blocked.incomplete?.id===id&&sameActivation(blocked.incomplete,provider))
      })
    })
    await activatePlugins(pending,start)
  }
  return {execute,menu,change,listCommands,invokeCommand,settingsTarget,has:id=>!!command(id),
    activationStatus(name){
      const item=live.get(name)
      return {active:!!item,subscriptions:item?.subscriptions.size??0}
    },
    settings:name=>settingsTarget(name)?.operation,
    sync,
    ready:()=>queue,dispose:()=>{
      closed=true
      for(const {dispose} of starting.values())dispose()
      for(const item of live.values())item.dispose()
    }}
}

// Only in-page services and commands need their provider's UI to be ready.
// Runtime services have a separate lifecycle. Optional cycles are broken in
// catalog order so one participant can start and observe later registrations.
async function activatePlugins(plugins,start){
  const providers=new Map(),commands=new Map(),scheduled=new Map(),visiting=new Set()
  // Leave capacity in the host's bounded request queue for interactive work.
  // A consumer waiting on a provider never holds a slot.
  const waiting=[]
  const versions=entries=>Object.entries(entries??{}).filter(([,v])=>Number.isSafeInteger(v)&&v>0)
  let slots=6
  async function run(plugin){
    if(slots)slots--
    else await new Promise(resolve=>waiting.push(resolve))
    try{await start(plugin)}
    finally{
      if(waiting.length)waiting.shift()()
      else slots++
    }
  }
  for(const p of plugins){
    for(const [id,v] of versions(p.activation?.provides))providers.set(id+'@'+v,p)
    for(const id of p.activation?.commands??[])commands.set(id,p)
  }
  function schedule(p){
    if(!p||visiting.has(p))return
    if(scheduled.has(p))return scheduled.get(p)
    visiting.add(p)
    const dependencies=[
      ...versions(p.activation?.uses).map(([id,v])=>providers.get(id+'@'+v)),
      ...(p.activation?.calls??[]).map(id=>commands.get(id))
    ]
    const ready=Promise.all(dependencies.map(schedule)).then(()=>run(p))
    scheduled.set(p,ready)
    visiting.delete(p)
    return ready
  }
  await Promise.all(plugins.map(schedule))
}

function summaries({active,recent,revision},control){
  const brief=({id,revision,source,native,external,name,kind,state,stage,step,startedAt,endedAt,ms,canStop,canPause,canResume})=>
    ({id,revision,source,native,external,name,kind,state,stage,step,startedAt,endedAt,ms,canStop:control&&canStop,canPause:control&&canPause,canResume:control&&canResume})
  return {revision,active:active.map(brief),recent:recent.map(brief)}
}
