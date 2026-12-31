// SPDX-License-Identifier: MPL-2.0
// Runtime Service API v1. The process owns stdout. All requests, task controls
// and broker replies share one reader, even while a method awaits the host.
import {randomUUID,randomBytes,createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {isAbsolute} from 'node:path'
import {createInterface} from 'node:readline'

function privateStorage(hello,permissions){
  const invalid=()=>{throw Error('服务存储授权或目录无效')}
  if(permissions.has('data.root')||Object.hasOwn(hello,'root'))invalid()
  const storage=hello.storage
  if(!permissions.has('data.private')){
    if(storage!==undefined||permissions.has('data.exchange'))invalid()
    return
  }
  const valid=value=>typeof value==='string'&&!value.includes('\0')&&isAbsolute(value)
  if(storage?.version!==1||typeof storage.id!=='string'||!/^[a-f0-9]{64}$/.test(storage.id)||!valid(storage.directory))invalid()
  const result={version:1,id:storage.id,directory:storage.directory}
  if(permissions.has('data.exchange')){
    if(!valid(storage.exchange)||storage.exchange===storage.directory)invalid()
    result.exchange=storage.exchange
  }else if(storage.exchange!==undefined)invalid()
  return Object.freeze(result)
}

const identifier=value=>typeof value==='string'&&/^[a-zA-Z0-9_-]{1,64}$/.test(value)
const text=(value,limit)=>Array.from(String(value)).slice(0,limit).join('')

// Same projection as rmt-service-contract. Identifiers in this vocabulary
// are ASCII and arrays are sets. Numeric-looking object keys need lexical
// ordering even when the JS runtime enumerates them as integer indices.
function canonical(value){
  if(Array.isArray(value))return '['+value.map(canonical).sort().join(',')+']'
  if(value===null||typeof value!=='object')return JSON.stringify(value)
  return '{'+Object.keys(value).sort().map(k=>JSON.stringify(k)+':'+canonical(value[k])).join(',')+'}'
}
function pick(object,keys){
  return Object.fromEntries(keys.filter(key=>Object.hasOwn(object,key)).map(key=>[key,object[key]]))
}
export function contractDigest(contract){
  const wire=pick(contract,['publisher','contractId','requires','initializer','resume','quiesce','drain','events'])
  wire.operations=Object.fromEntries(Object.entries(contract.operations).map(([name,rule])=>[name,
    pick(rule,['optional','params','result','requires','write','receipt','picker','approval','runAuthority','delegation','skills','task'])]))
  if(Object.values(wire.operations).some(rule=>Object.hasOwn(rule,'delegation')||rule.skills?.toolSet)&&Object.hasOwn(contract,'toolSets'))
    wire.toolSets=contract.toolSets
  return createHash('sha256').update(canonical(wire)).digest('hex')
}
function registration(handlers,hooks,channel){
  const manifest=JSON.parse(readFileSync('plugin.json','utf8').replace(/^\uFEFF/,''))
  const spec=manifest.extensions['local.rmt.workbench'].runtimeService
  const {contract}=channel===undefined?spec:spec.channels[channel]
  return {api:1,contractId:contract.contractId,digest:contractDigest(contract),
    methods:[...handlers.keys()].sort(),hooks:[...hooks.keys()].sort()}
}

function taskProvider(hello,send,lifetime,reserved){
  const {taskSource:source}=hello,separateHandles=hello.taskIdentity===1
  const waiting=new Map(),origins=new Map()
  let serial=0
  // A producer's run number can be reused. Each new execution has its own
  // private handle on a connection that negotiated taskIdentity.
  const live=new Map(),controlsByHandle=new Map()
  function runId(id=randomUUID()){
    if(typeof id!=='string'||!id||Buffer.byteLength(id)>256||id.startsWith('ext:')||live.has(id))
      throw TypeError('运行 ID 无效或已占用')
    return id
  }
  function report(data){
    if(!source)throw Error('服务未声明 taskSource')
    send({op:'task',source,...data})
  }
  function metadata({name,kind='服务任务',owner,parentId,traceId,parentName,detached=false}){
    if(typeof name!=='string'||!name.trim())throw TypeError('请提供任务名称')
    for(const value of [owner,parentId,traceId]){
      if(value!=null&&(typeof value!=='string'||Buffer.byteLength(value)>256))throw TypeError('任务标识无效')
    }
    return {name:text(name,512),kind:text(kind,128),owner,parentId,traceId,detached:!!detached,
      parentName:parentName==null?undefined:text(parentName,512)}
  }
  function activity({state='skipped',result='',...info}){
    if(!['skipped','error'].includes(state))throw TypeError('无效的任务记录')
    report({...metadata(info),id:runId(info.id),activity:true,state,result:text(result,4096)})
  }
  function prepare(info,admission){
    if(reserved())throw Error('正在准备停用或重启')
    lifetime.throwIfAborted()
    const id=runId(info.id),meta=metadata(info)
    if(info.indicator!==undefined&&typeof info.indicator!=='boolean')throw TypeError('持续提示要求无效')
    if(info.indicator===true){
      if(!admission||hello.taskIndicator!==1)throw Error('持续提示需要 tasks.indicator.v1 与确认登记')
      meta.indicator=true
    }
    const wire=admission??(separateHandles?randomUUID():id)
    const binding={id:wire,...(separateHandles?{runId:id}:{})}
    const {stop,pause,resume}=info
    const controls={stop,pause,resume}
    const pausable=typeof pause==='function'&&typeof resume==='function'
    let state='running',busy=false,closed=false
    function publish(patch){
      const ready=!busy&&!closed
      report({...binding,state,canPause:ready&&pausable&&state==='running',
        canResume:ready&&pausable&&state==='paused',
        canStop:!closed&&state!=='stopping'&&typeof stop==='function',...patch})
    }
    function progress({state:next,step,stage}){
      if(step!=null&&(!Number.isSafeInteger(step)||step<0))throw TypeError('无效的步骤序号')
      if(next!==undefined){
        if(!['queued','running','checking','approval','paused'].includes(next))throw TypeError('无效的任务阶段')
        state=next
      }
      return {step,stage:stage===undefined?undefined:text(stage,128)}
    }
    function update(patch){
      if(!closed&&!busy&&state!=='stopping')publish(progress(patch))
    }
    function finish(outcome='success',result=''){
      if(closed)return
      if(!['success','stopped','error'].includes(outcome))throw TypeError('无效的任务结果')
      state=outcome
      closed=true
      live.delete(id)
      controlsByHandle.delete(wire)
      origins.delete(wire)
      publish({result:text(result,4096)})
    }
    async function control(action){
      if(closed||state==='stopping'||!Object.hasOwn(controls,action)||typeof controls[action]!=='function')return
      const stopping=action==='stop'
      if(!stopping&&(busy||!pausable||state!==(action==='pause'?'running':'paused')))return
      if(stopping)state='stopping'
      else busy=true
      publish()
      try{
        // A callback resolves only after its executor has confirmed the action.
        // A natural finish while waiting for confirmation always wins.
        await controls[action]()
        if(stopping)return finish('stopped')
        if(closed||state==='stopping')return
        state=action==='pause'?'paused':'running'
        busy=false
        publish()
      }catch{
        if(stopping||state!=='stopping')finish('error','任务控制失败，请核对实际执行情况。')
      }
    }
    const initial=progress(info)
    function begin(taskId){
      publish(admission?initial:{start:true,...meta,...initial})
      live.set(id,wire)
      controlsByHandle.set(wire,control)
      return {id,update,finish,...(admission?{taskId}:{})}
    }
    return {id,wire,binding,meta,begin,finish,canStop:typeof stop==='function'}
  }
  const start=info=>prepare(info).begin()
  // Waiting for permission to begin and running a job are disjoint.
  // A timeout asks about the original request once; it never starts a second job.
  async function registerTask(info,{signal,timeout=5000}={},fromCall){
    if(!source||!separateHandles||hello.taskAdmission!==1)throw Error('需要 tasks.admission.v1 和 taskSource')
    if(!Number.isSafeInteger(timeout)||timeout<20||timeout>30000)throw Error('任务登记等待时间无效')
    if(!Number.isSafeInteger(++serial))throw Error('任务登记序号已用尽')
    const request=serial,job=prepare(info,request)
    if(!job.canStop)throw Error('任务登记需要停止回调')
    const cancelled=signal?AbortSignal.any([signal,lifetime]):lifetime
    cancelled.throwIfAborted()
    return new Promise((resolve,reject)=>{
      let timer
      function receive(receipt){
        if(!waiting.delete(request))return
        clearTimeout(timer)
        cancelled.removeEventListener('abort',abort)
        live.delete(job.id)
        controlsByHandle.delete(job.wire)
        const {state,taskId}=receipt
        if(!cancelled.aborted&&state==='active'&&typeof taskId==='string'&&taskId.length&&taskId.length<=256){
          try{
            const handle=job.begin(taskId)
            if(fromCall!==undefined)origins.set(request,Object.freeze({id:job.id,taskId}))
            resolve(handle)
          }catch(error){reject(error)}
          return
        }
        if(!['rejected','terminal'].includes(state))job.finish('stopped','任务未开始')
        reject(Error(state==='rejected'?'宿主拒绝任务登记':'未能确认任务登记或任务已停止，没有开始执行。'))
      }
      const abort=()=>receive({state:'stopping'})
      waiting.set(request,receive)
      live.set(job.id,job.wire)
      controlsByHandle.set(job.wire,action=>{if(action==='stop')abort()})
      cancelled.addEventListener('abort',abort,{once:true})
      timer=setTimeout(()=>{
        try{report({...job.binding,query:true})}
        catch{return receive({state:'unknown'})}
        timer=setTimeout(()=>receive({state:'unknown'}),timeout)
      },timeout)
      try{report({...job.binding,...job.meta,fromCall,start:true,state:'queued',canStop:true})}
      catch{receive({state:'rejected'})}
    })
  }
  const admit=(info,options)=>registerTask(info,options)
  return {api:{start,admit,activity},idle:()=>live.size===0,linked:hello.taskContinuation===1,
    handover:hello.taskHandover===1,
    admitFrom:(id,info,options)=>registerTask(info,options,id),
    lookup({admission,taskId}){
      const task=origins.get(admission)
      if(!task||task.taskId!==taskId)throw Error('原任务已结束或任务身份无效')
      return task
    },
    receipt:ack=>waiting.get(ack?.request)?.(ack),
    control:(wire,action)=>controlsByHandle.get(wire)?.(action)}
}

// Business code proposes a credential. Only the host can commit the
// proposed interaction after validating the reply on the original call.
// This object cannot be supplied by a caller or reused for another offer.
function handoverOffer(proposal,task,signal){
  const valid=s=>typeof s==='string'&&s.length>0&&s.length<=256
  const identity=peer=>{
    if(!valid(peer?.name)||!valid(peer.stamp)||!valid(peer.activationId))throw Error('工作区身份无效')
    return Object.freeze({name:peer.name,stamp:peer.stamp,activationId:peer.activationId})
  }
  if(!valid(task?.interaction)||!valid(proposal?.id)||proposal.id===task.interaction)
    throw Error('接管请求无效')
  const from=identity(proposal.from),to=identity(proposal.to)
  if(from.activationId===to.activationId)throw Error('当前工作区已持有交互资格')
  let accepted,credential
  const handover=Object.freeze({id:proposal.id,from,to,
    accept(value){
      signal.throwIfAborted()
      if(accepted||value==null)throw Error('接管提议须包含新的业务凭据且只能接受一次')
      credential=value
      accepted=Object.freeze(Object.create(null))
      return accepted
    }
  })
  return {handover,confirm(value){
    if(!accepted||value!==accepted)throw Error('服务未接受本次接管')
    return credential
  }}
}

function validAttempt(a,i,attempts){
  if(a?.number!==i+1||!Number.isSafeInteger(a.startedAt)||a.startedAt<0)return false
  const {delivery,reported}=a.evidence??{}
  if(!['unconfirmed','notSent','responded'].includes(delivery))return false
  if(reported!==undefined&&(delivery!=='responded'||!['none','applied','unknown'].includes(reported)))return false
  if(i+1<attempts.length)return a.state==='failed'&&delivery==='notSent'
  if(a.state==='unresolved')return delivery==='unconfirmed'
  if(a.state==='returned')return delivery==='responded'&&reported===undefined
  return a.state==='failed'||a.state==='blocked'
}

function broker(send){
  let serial=0,closed=false
  const pending=new Map()
  const operations=new WeakMap()
  function operation(){
    const handle=Object.freeze({id:randomBytes(24).toString('base64url')})
    operations.set(handle,0)
    return handle
  }
  function attempt(handle){
    const previous=operations.get(handle)
    if(previous===undefined)throw TypeError('工具操作不属于当前连接')
    const number=previous+1
    operations.set(handle,number)
    return {id:handle.id,number}
  }
  async function status(mode,operationId){
    if(typeof operationId!=='string'||!/^[A-Za-z0-9_-]{32}$/.test(operationId))throw TypeError('工具操作编号无效')
    const receipt=await call('toolStatus',{mode,operationId})
    if(receipt?.id!==operationId||!Array.isArray(receipt.attempts)||!receipt.attempts.length||
      !receipt.attempts.every(validAttempt))throw Error('工具操作记录不匹配')
    return receipt
  }
  async function call(op,params={},options={}){
    if(closed)throw Error('平台已断开')
    const {signal,beforeClick}=options
    signal?.throwIfAborted()
    const rpc=++serial
    const {promise,resolve,reject}=Promise.withResolvers()
    const cancel=()=>send({op:'cancel',rpc})
    const timeout=setTimeout(()=>{
      if(op==='invoke'||op==='service')cancel()
      reject(Error('平台调用超时，执行结果未知'))
    },1800000)
    pending.set(rpc,{resolve,reject,signal,beforeClick})
    try{
      send({op,rpc,...params})
      signal?.addEventListener('abort',cancel,{once:true})
      return await promise
    }finally{
      clearTimeout(timeout)
      signal?.removeEventListener('abort',cancel)
      pending.delete(rpc)
    }
  }
  async function receive({rpc,check,error,result}){
    const job=pending.get(rpc)
    if(!job)return
    if(check){
      let checked={Err:'Changed'}
      try{
        job.signal?.throwIfAborted()
        const value=await job.beforeClick?.(job.signal)
        if(typeof value==='string')checked={Ok:value}
      }catch{ /* Reject the click if there is no fresh verification. */ }
      if(pending.has(rpc))send({op:'checked',rpc,result:job.signal?.aborted?{Err:'Cancelled'}:checked})
    }else if(error!=null)job.reject(Error(String(error)))
    else job.resolve(result)
  }
  function close(){
    closed=true
    for(const job of pending.values())job.reject(Error('平台已断开'))
    pending.clear()
  }
  async function entries(mode,{monitor}={}){
    const batch=++serial
    let released=false
    function release(){
      if(!released)send({op:'release',batch})
      released=true
    }
    try{
      const list=await call('entries',{mode,batch,monitor:monitor===undefined?null:[monitor,batch]})
      const tools=list.map(({spec,remember},index)=>{
        const readOnly=spec.readOnly===true
        function active(){if(released)throw Error('工具已释放')}
        return {
          spec,
          remember:remember?async()=>{active();await call('remember',{batch,index})}:undefined,
          async invoke(args,{signal,selector,beforeClick,trace='',scope='',operation:handle=operation()}={}){
            active()
            signal?.throwIfAborted()
            const invocation=attempt(handle)
            let reply
            try{
              reply=await call('invoke',{args,batch,index,selector,check:!!beforeClick,trace,scope,
                operation:invocation,evidenceVersion:1},{signal,beforeClick})
            }catch(cause){
              throw Object.assign(Error(cause?.message??'平台调用中断',{cause}),
                {operation:invocation,evidence:{delivery:'unconfirmed'}})
            }
            if(reply&&Object.hasOwn(reply,'Ok'))return reply.Ok
            const cause=reply?.Err
            const evidence={delivery:'unconfirmed'}
            if(cause?.NotSent!=null)evidence.delivery='notSent'
            else if(cause?.Reported){
              evidence.delivery='responded'
              if(cause.Reported.effect!=null)evidence.reported=cause.Reported.effect
              // Legacy handlers may still consult cause.Reported.effect alone.
              if(!readOnly&&evidence.reported==='none')cause.Reported.effect='unknown'
            }
            throw Object.assign(Error('工具调用失败',{cause}),{operation:invocation,evidence})
          }
        }
      })
      return {tools,release}
    }catch(error){release();throw error}
  }
  const shortcut=(action,key)=>call('shortcuts',{action,key})
  return {receive,close,idle:()=>pending.size===0,
    services(request,signal,live){
      async function exchange(data,scope){
        const active=scope?AbortSignal.any([scope,signal]):signal
        active.throwIfAborted()
        if(!live())throw Object.assign(Error('原服务调用已结束'),{code:'notDispatched'})
        const reply=await call('service',{request,...data},{signal:active})
        if(!reply||typeof reply!=='object')throw Error('服务调用未收到有效回执')
        if(reply.error)throw Object.assign(Error(reply.error.detail||'服务调用失败'),{code:reply.error.code})
        if(!Object.hasOwn(reply,'value'))throw Error('服务调用结果未知')
        return reply.value
      }
      return Object.freeze({async discover(service,version,{signal}={}){
        if(!identifier(service)||!Number.isSafeInteger(version)||version<1)throw TypeError('无效的服务或版本')
        const ref=await exchange({service,version},signal)
        if(ref===null)return undefined
        if(ref.service!==service||ref.version!==version||!ref.instance||!Array.isArray(ref.operations))
          throw Error('目标服务注册无效')
        const operations=Object.freeze(ref.operations)
        return Object.freeze({...ref,operations,supports:name=>operations.includes(name),
          async call(operation,params={},{signal}={}){
            if(!operations.includes(operation))throw Object.assign(Error('目标服务未开放该方法'),{code:'notDispatched'})
            return exchange({service,version,instance:ref.instance,operation,params},signal)
          }})
      }})
    },
    async delegate(request,token,signal){
      const result=await call('delegate',{request,token},{signal})
      if(result!==null)throw Error('工具委托确认无效。')
      return null
    },
    tools:{entries,operation,status,snapshot:()=>call('snapshot')},
    shortcuts:{register:key=>shortcut('register',key),unregister:key=>shortcut('unregister',key),
      held:key=>shortcut('held',key),drain:()=>shortcut('drain'),arm:key=>shortcut('arm',key),release:key=>shortcut('release',key)}}
}

// Both transports use the same task provider, broker, cancellation and
// method table. Nothing on this endpoint can consume another one's replies.
function endpoint(name,version,activate,write,channel){
  const running=new Map(),handlers=new Map(),hooks=new Map()
  const cleanups=[]
  const lifetime=new AbortController()
  let started=false,reservation,frozen=false
  const failures=new WeakMap()
  function failure(code,detail){
    if(!identifier(code)||code==='notDispatched')throw TypeError('服务错误代码无效')
    const error=Error(text(detail,512))
    failures.set(error,code)
    return error
  }
  function send(value){
    if(!started)throw Error('请在服务就绪后调用平台')
    if(!lifetime.signal.aborted)write(value)
  }
  const platform=broker(send)
  let tasks
  function emit(topic,data){
    if(!identifier(topic)||name.length+1+topic.length>=128)throw Error('事件名称无效')
    send({event:name+'.'+topic,data})
  }
  function register(map,key,fn){
    if(frozen||!identifier(key)||map.has(key)||typeof fn!=='function')throw Error('无效或重复的服务方法 '+key)
    map.set(key,fn)
  }
  async function init(hello){
    if(hello.api!==1||hello.service!==name||hello.version!==version)throw Error('服务版本不匹配')
    tasks=taskProvider(hello,send,lifetime.signal,()=>!!reservation)
    const permissions=new Set(hello.permissions)
    const dispose=await activate({
      id:name,version,failure,signal:lifetime.signal,storage:privateStorage(hello,permissions),windowSession:hello.window,
      providerStamp:hello.providerStamp,
      taskSource:hello.taskSource,permissions:Object.freeze([...permissions]),
      onDispose(fn){
        if(typeof fn!=='function')throw TypeError('需要清理函数')
        cleanups.push(fn)
      },
      register:(method,fn)=>register(handlers,method,fn),emit,
      on(event,fn){
        if(!['background','resume','hide','idle','quiesce','drain','emergency'].includes(event))throw Error('未知服务事件')
        register(hooks,event,fn)
      },
      log(level,message,{trace='',scope='',detail=null}={}){
        if(!permissions.has('journal.write'))throw Error('未声明 journal.write')
        if(!['error','warn','info','debug'].includes(level))throw Error('未知日志级别')
        send({op:'log',level,message,trace,scope,detail,source:name})
      },
      tasks:tasks.api,tools:platform.tools,shortcuts:platform.shortcuts
    })
    if(lifetime.signal.aborted){
      if(typeof dispose==='function')await dispose()
      return
    }
    if(typeof dispose==='function')cleanups.push(dispose)
    const ready={op:'ready',api:1,service:name}
    if(hello.ping===true)ready.ping=true
    if(hello.emergencyReceipts===true&&hooks.has('emergency'))ready.emergencyReceipts=true
    frozen=hello.registration===1
    if(frozen)Object.assign(ready,{version,registration:registration(handlers,hooks,channel)})
    started=true
    send(ready)
  }
  function release(id){
    if(!reservation||reservation.id!==id)return
    const {controller}=reservation
    reservation=undefined
    controller.abort()
  }
  async function dispatch({method,id,params,delegation,taskOrigin,continuation,handover,skills,callerScope,serviceClient}){
    const controller=new AbortController()
    const {signal}=controller
    running.set(id,controller)
    try{
      let value
      const idle=()=>running.size===1&&tasks.idle()&&platform.idle()
      const ready=async()=>idle()&&(!hooks.has('idle')||await hooks.get('idle')()===true&&idle())
      if(method==='runtime.quiesce'||method==='runtime.drain'){
        // A drain acknowledges the producer's pause, not completion of its
        // outstanding work. Cancellation only releases this exact lease.
        const hook=method.slice(8),draining=hook==='drain'
        value=false
        if(!reservation&&(draining||idle())&&hooks.has(hook)){
          const lease={id,draining,held:false,controller:new AbortController()}
          reservation=lease
          try{
            const paused=await hooks.get(hook)({signal:lease.controller.signal})
            lease.held=value=paused===true&&reservation===lease&&!signal.aborted&&(draining||idle())
          }finally{
            if(!lease.held&&reservation===lease)release(id)
          }
        }
      }else if(method==='runtime.drained'){
        const lease=reservation
        value=!!lease?.draining&&lease.held&&params?.reservation===lease.id&&await ready()&&lease===reservation
      }else if(method==='runtime.idle'){
        value=!reservation&&await ready()&&!reservation
      }else if(reservation&&['runtime.resume','runtime.background'].includes(method)){
        throw Error('正在准备停用或重启')
      }else if(method==='runtime.resume'){
        const resume=hooks.get('resume')
        if(!resume)throw Error('未注册后台恢复方法')
        value=await resume(params)
      }else if(['runtime.background','runtime.hide'].includes(method)){
        value=await hooks.get(method.slice(8))?.(params)
      }else{
        const task=tasks.linked&&continuation?tasks.lookup(continuation):undefined
        if(reservation&&(!reservation.draining||!task))throw Error('正在准备停用或重启')
        const fn=handlers.get(method.slice(name.length+1))
        if(!fn||!method.startsWith(name+'.'))throw Error('未知方法')
        const context={signal,emit(topic,data){signal.throwIfAborted();emit(topic,data)}}
        if(serviceClient===true)context.services=platform.services(id,signal,()=>running.get(id)===controller)
        if(typeof callerScope==='string'&&/^[a-f0-9]{64}$/i.test(callerScope))context.callerScope=callerScope
        if(skills!==undefined){
          if(!Array.isArray(skills)||!skills.length||skills.length>8||skills.some(s=>
            !['manual','read','automatic'].includes(s?.mode)||typeof s.instructions!=='string'||!Array.isArray(s.resources)))
            throw Error('技能交付无效')
          context.skills=Object.freeze(skills)
        }
        if(task){
          if(continuation.interaction!==undefined){
            if(!tasks.handover||typeof continuation.interaction!=='string'||!continuation.interaction)
              throw Error('工作区交互身份无效')
            context.task=Object.freeze({...task,interaction:continuation.interaction})
          }else context.task=task
        }
        if(handover!==undefined){
          if(!tasks.handover||!task||taskOrigin||delegation)throw Error('未协商工作区接管')
          const offer=handoverOffer(handover,context.task,signal)
          context.handover=offer.handover
          const credential=offer.confirm(await fn(params,context))
          signal.throwIfAborted()
          tasks.lookup(continuation)
          send({id,value:credential,acceptedHandover:handover.id})
          return
        }
        if(tasks.linked&&taskOrigin===true&&!task){
          context.admitTask=(info,{timeout}={})=>{
            if(running.get(id)!==controller)throw Error('原服务调用已结束')
            return tasks.admitFrom(id,info,{signal,timeout})
          }
        }
        if(typeof delegation==='string')context.delegate=()=>platform.delegate(id,delegation,signal)
        value=await fn(params,context)
      }
      if(!signal.aborted)send({id,value:value??null})
    }catch(error){
      if(!signal.aborted)send({id,error:{code:failures.get(error)??'service',detail:error?.message??String(error)}})
    }finally{running.delete(id)}
  }
  function receive(msg){
    if(!started||lifetime.signal.aborted)throw Error('服务尚未就绪或已关闭')
    if(msg.cancel!=null){release(msg.cancel);running.get(msg.cancel)?.abort();return}
    if(msg.rpc!=null){void platform.receive(msg);return}
    if(msg.taskAdmission!=null){tasks.receipt(msg.taskAdmission);return}
    if(msg.control!=null){void tasks.control(msg.run,msg.control);return}
    if(msg.emergency===true){
      const hook=hooks.get('emergency')
      const reply=accepted=>{
        if(typeof msg.emergencyReceipt==='string'&&!lifetime.signal.aborted)
          send({emergencyReceipt:msg.emergencyReceipt,accepted})
      }
      Promise.resolve().then(()=>hook?.()).then(()=>reply(!!hook),()=>{
        console.error('急停处理失败')
        reply(false)
      })
        .catch(()=>console.error('急停回执发送失败'))
      return
    }
    if(!Number.isSafeInteger(msg.id)||running.has(msg.id)||reservation?.id===msg.id||typeof msg.method!=='string')throw Error('无效服务请求')
    if(msg.method==='runtime.ping'){send({id:msg.id,value:true});return}
    void dispatch(msg)
  }
  async function close(){
    if(lifetime.signal.aborted)return
    lifetime.abort()
    if(reservation)release(reservation.id)
    for(const controller of running.values())controller.abort()
    platform.close()
    for(const cleanup of cleanups.reverse()){
      try{await cleanup()}catch{process.exitCode=1}
    }
  }
  return {init,receive,close}
}

const write=message=>process.stdout.write(JSON.stringify(message)+'\n')

export async function serve(name,version,activate){
  const input=createInterface({input:process.stdin,crlfDelay:Infinity})
  const service=endpoint(name,version,activate,write)
  try{
    let ready=false
    for await(const line of input){
      const msg=JSON.parse(line)
      if(!ready){await service.init(msg);ready=true;continue}
      if(msg.shutdown===true)break
      service.receive(msg)
    }
  }finally{
    input.close()
    await service.close()
  }
}

export async function serveChannels(implementations){
  const input=createInterface({input:process.stdin,crlfDelay:Infinity})
  const live=new Map(),closing=new Set()
  function stop(channel){
    const service=live.get(channel)
    if(!service)return
    live.delete(channel)
    const finished=service.close().finally(()=>closing.delete(finished))
    closing.add(finished)
  }
  function open(hello){
    if(hello.api!==1||!hello.channels||typeof hello.channels!=='object'||Array.isArray(hello.channels))
      throw Error('缺少共享进程的能力声明')
    for(const [channel,request] of Object.entries(hello.channels)){
      if(!identifier(channel)||request?.service!==channel||request.registration!==1)
        throw Error('无效的服务通道')
      const {version,activate}=Object.hasOwn(implementations,channel)?implementations[channel]??{}:{}
      const send=frame=>write({channel,frame})
      const service=endpoint(channel,version,activate,send,channel)
      live.set(channel,service)
      // A slow or incompatible implementation must not hold the other
      // registrations or expose the contents of its initialization error.
      void service.init(request).catch(()=>{
        if(live.has(channel)){
          send({api:1,op:'rejected',service:channel})
          stop(channel)
        }
      })
    }
  }
  try{
    let ready=false
    for await(const line of input){
      const msg=JSON.parse(line)
      if(!ready){open(msg);ready=true;continue}
      if(msg.shutdown===true)break
      const {channel,frame}=msg
      if(frame?.shutdown===true){stop(channel);continue}
      const service=live.get(channel)
      if(!service)continue
      service.receive(frame)
    }
  }finally{
    input.close()
    for(const name of live.keys())stop(name)
    await Promise.all(closing)
  }
}
