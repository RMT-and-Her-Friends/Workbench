// Runtime for isolated UI plugins. The host supplies platform adapters and
// verified module bytes. No plugin names or executor types belong here.
export function createWorkbench({load,platform,tasks,report,activationTimeout=5000}) {
  const live=new Map(),commands=new Map(),services=new Map(),events=new Map()
  let queue=Promise.resolve()
  const guarded=fn=>(...args)=>{
    try{return fn(...args)?.catch?.(report)}catch(error){report(error)}
  }
  function emit(topic,data){
    if(topic==='commands.changed')platform.commandsChanged?.()
    for(const fn of [...events.get(topic)??[]])fn(data)
  }
  function execute(id,...args){
    const item=commands.get(id)
    if(!item)throw new Error('命令不可用 '+id)
    return item.run(...args)
  }
  function menu(slot){
    return [...commands.values()].filter(c=>c.slot===slot).map(({id,label,role,icon})=>
      ({id,label,role,icon,run:()=>execute(id)}))
  }
  async function start(plugin){
    const {name,stamp}=plugin
    const module=await load(name,stamp)
    const {manifest,html}=module
    const controller=new AbortController(),{signal}=controller
    const close=[]
    const check=()=>{if(signal.aborted)throw new Error(name+' 已停用')}
    function own(fn){
      if(typeof fn!=='function')throw new Error('需要清理函数')
      if(signal.aborted)guarded(fn)()
      else close.push(fn)
      return fn
    }
    function dispose(){
      controller.abort()
      for(const fn of close.reverse())guarded(fn)()
      live.delete(name)
    }
    function on(topic,fn){
      check()
      if(!topic.startsWith(name+'.')&&!manifest.listens?.includes(topic))throw new Error('未声明事件 '+topic)
      const listener=guarded(data=>{if(!signal.aborted)return fn(data)})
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
      commands.set(id,{...meta,run,owner:name})
      own(()=>{commands.delete(id);emit('commands.changed',id)})
      emit('commands.changed',id)
    }
    function provide(id,version,api){
      check()
      if(!Number.isInteger(version)||version<1||manifest.provides?.[id]!==version||services.has(id))
        throw new Error('服务未声明或重复 '+id)
      const scoped=Object.fromEntries(Object.entries(api).map(([key,fn])=>[key,(...args)=>{check();return fn(...args)}]))
      services.set(id,{version,api:Object.freeze(scoped)})
      own(()=>{services.delete(id);emit('services.changed',id)})
      emit('services.changed',id)
    }
    function get(id,version){
      check()
      if(!Number.isInteger(version)||manifest.uses?.[id]!==version)throw new Error('服务依赖未声明 '+id)
      const service=services.get(id)
      return service?.version===version?service.api:undefined
    }
    const dependencies={...manifest.uses,...manifest.requiresServices}
    function dependency(service,version){
      check()
      if(!Number.isSafeInteger(version)||version<1||dependencies[service]!==version)
        throw new Error('服务依赖未声明 '+service)
    }
    async function discover(service,version){
      dependency(service,version)
      const matches=(await platform.serviceCatalog()).filter(s=>s.name===service&&s.version===version)
      check()
      if(matches.length!==1)return undefined
      return Object.freeze({
        version,call:(operation,params,options)=>call(service,version,operation,params,options),
        on:(topic,fn)=>subscribe(service,version,topic,fn)
      })
    }
    function call(service,version,operation,params,options={}){
      dependency(service,version)
      const stop=options.signal?AbortSignal.any([signal,options.signal]):signal
      stop.throwIfAborted()
      return platform.callService({caller:name,stamp,service,version,operation,params,timeout:options.timeout},stop)
    }
    function subscribe(service,version,topic,fn){
      dependency(service,version)
      if(!/^[a-zA-Z][a-zA-Z0-9_-]*$/.test(topic))throw new Error('无效事件')
      const permitted=()=>!platform.canSubscribe||platform.canSubscribe(service,version,manifest.servicePermissions?.[service])
      if(!permitted())throw new Error('未授权订阅该服务')
      const channel=new AbortController()
      platform.watchService(service+'.'+topic,guarded(data=>{if(permitted())return fn(data)}),channel.signal)
      return own(()=>channel.abort())
    }
    try{
      for(const [id,v] of Object.entries(manifest.requiresServices??{})){
        if(!await discover(id,v))throw new Error('请安装并启用 '+id+' v'+v)
      }
      const ctx={id:name,signal,onDispose:own,subscriptions:{add:own},
        commands:{register,execute:(id,...args)=>{
          check()
          if(commands.get(id)?.owner!==name&&!manifest.calls?.includes(id))throw new Error('未声明命令调用 '+id)
          return execute(id,...args)
        },has:id=>commands.has(id),menu:slot=>{
          check()
          if(!manifest.menus?.includes(slot))throw new Error('未声明菜单 '+slot)
          return menu(slot).map(item=>({...item,run:()=>{check();return item.run()}}))
        }},
        services:{provide,get,discover,call,subscribe},
        events:{on,emit:(topic,data)=>{
          check()
          if(!topic.startsWith(name+'.'))throw new Error('事件必须使用插件命名空间')
          emit(topic,data)
        }},
        ...platform.context({name,stamp,manifest,html,signal,own,require})}
      if(allowed('tasks.read')||allowed('tasks.summary')){
        const read=snapshot=>allowed('tasks.read')?snapshot:summaries(snapshot)
        ctx.tasks={snapshot:()=>{check();return read(tasks.snapshot())},
          sources:()=>{check();return tasks.sources()},
          subscribe:fn=>{
            check()
            const listener=guarded(fn)
            return own(tasks.subscribe(data=>{if(!signal.aborted)listener(read(data))}))
          },
          control:(record,action)=>{
            require('tasks.control')
            const target=tasks.snapshot().active.find(t=>t.id===record.id&&t.source===record.source&&(t.revision===record.revision||action==='stop'&&t.canStop&&(t.external||t.native)))
            if(!target||!['pause','resume','stop'].includes(action))return false
            return tasks.control(target,action)
          }}
        if(allowed('tasks.read')){
          ctx.tasks.refresh=()=>{check();return tasks.refresh()}
          for(const key of ['actions','attributes','prompt','toolbar','acknowledge'])
            ctx.tasks[key]=(...args)=>{require('tasks.control');return tasks[key](...args)}
        }
      }
      if(allowed('tasks.provide')){
        ctx.tasks??={}
        ctx.tasks.present=(source,adapter)=>{
          require('tasks.provide')
          if(source!==manifest.taskSource)throw new Error('未声明任务来源 '+source)
          const binding=tasks.present(source,adapter)
          own(()=>binding.dispose())
          return binding
        }
        ctx.tasks.register=(source,adapter)=>{
          require('tasks.provide')
          if(source!==manifest.taskSource)throw new Error('未声明任务来源 '+source)
          const provider=tasks.register(source,adapter)
          own(()=>{provider.dispose();return platform.releaseSource?.(source)})
          return provider
        }
      }
      let timer
      try{
        await Promise.race([platform.isolate(ctx,module),new Promise((_,reject)=>{
          timer=setTimeout(()=>reject(new Error('激活超时')),activationTimeout)
        })])
        live.set(name,{stamp,dispose,requires:manifest.requiresServices})
      }finally{clearTimeout(timer)}
    }catch(error){dispose();throw error}
  }
  async function reconcile(list){
    const wanted=new Map(list.filter(p=>p.enabled&&p.frontend).map(p=>[p.name,p]))
    for(const [id,item] of live)if(wanted.get(id)?.stamp!==item.stamp||
      Object.entries(item.requires??{}).some(([service,v])=>!list.some(p=>p.enabled&&p.runtimeService?.provides?.[service]===v)))item.dispose()
    for(const plugin of wanted.values())if(!live.has(plugin.name)){
      try{await start(plugin)}catch(error){report(new Error(plugin.name+' 启动失败，'+error.message))}
    }
  }
  return {execute,menu,has:id=>commands.has(id),
    settings:name=>[...commands.values()].find(c=>c.owner===name&&c.settings)?.id,
    sync:list=>queue=queue.then(()=>reconcile(list)),
    ready:()=>queue,dispose:()=>{for(const item of live.values())item.dispose()}}
}

function summaries({active,recent,revision}){
  const brief=({id,revision,source,native,external,name,kind,state,stage,step,startedAt,endedAt,ms,canStop,canPause,canResume})=>
    ({id,revision,source,native,external,name,kind,state,stage,step,startedAt,endedAt,ms,canStop,canPause,canResume})
  return {revision,active:active.map(brief),recent:recent.map(brief)}
}
