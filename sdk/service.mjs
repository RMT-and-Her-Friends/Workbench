// SPDX-License-Identifier: MPL-2.0
// Runtime Service API v1. The process owns stdout. All requests, task controls
// and broker replies share one reader, even while a method awaits the host.
import {randomUUID,randomBytes,createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {createInterface} from 'node:readline'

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
  const wire=pick(contract,['contractId','requires','initializer','resume','quiesce','events'])
  wire.operations=Object.fromEntries(Object.entries(contract.operations).map(([name,rule])=>[name,
    pick(rule,['optional','params','result','requires','write','receipt','picker','approval','runAuthority','delegation'])]))
  if(Object.values(wire.operations).some(rule=>Object.hasOwn(rule,'delegation'))&&Object.hasOwn(contract,'toolSets'))
    wire.toolSets=contract.toolSets
  return createHash('sha256').update(canonical(wire)).digest('hex')
}
function registration(handlers,hooks){
  const manifest=JSON.parse(readFileSync('plugin.json','utf8').replace(/^\uFEFF/,''))
  const {contract}=manifest.extensions['local.rmt.workbench'].runtimeService
  return {api:1,contractId:contract.contractId,digest:contractDigest(contract),
    methods:[...handlers.keys()].sort(),hooks:[...hooks.keys()].sort()}
}

function taskProvider(source,send){
  const live=new Map()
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
  function start(info){
    const id=runId(info.id),meta=metadata(info)
    const {stop,pause,resume}=info
    const controls={stop,pause,resume}
    const pausable=typeof pause==='function'&&typeof resume==='function'
    let state='running',busy=false,closed=false
    function publish(patch){
      const ready=!busy&&!closed
      report({id,state,canPause:ready&&pausable&&state==='running',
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
    publish({start:true,...meta,...progress(info)})
    live.set(id,control)
    return {id,update,finish}
  }
  return {api:{start,activity},idle:()=>live.size===0,control:(id,action)=>live.get(id)?.(action)}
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
      if(op==='invoke')cancel()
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
    async delegate(request,token,signal){
      const result=await call('delegate',{request,token},{signal})
      if(result!==null)throw Error('工具委托确认无效。')
      return null
    },
    tools:{entries,operation,status,snapshot:()=>call('snapshot'),skill:command=>call('skill',{command})},
    shortcuts:{register:key=>shortcut('register',key),unregister:key=>shortcut('unregister',key),
      held:key=>shortcut('held',key),drain:()=>shortcut('drain'),arm:()=>shortcut('arm'),release:()=>shortcut('release')}}
}

export async function serve(name,version,activate){
  const running=new Map(),handlers=new Map(),hooks=new Map()
  const cleanups=[]
  const input=createInterface({input:process.stdin,crlfDelay:Infinity})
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
    if(!lifetime.signal.aborted)process.stdout.write(JSON.stringify(value)+'\n')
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
    tasks=taskProvider(hello.taskSource,send)
    const permissions=new Set(hello.permissions)
    const dispose=await activate({
      id:name,version,failure,signal:lifetime.signal,root:hello.root,windowSession:hello.window,
      providerStamp:hello.providerStamp,
      taskSource:hello.taskSource,permissions:Object.freeze([...permissions]),
      onDispose(fn){
        if(typeof fn!=='function')throw TypeError('需要清理函数')
        cleanups.push(fn)
      },
      register:(method,fn)=>register(handlers,method,fn),emit,
      on(event,fn){
        if(!['background','resume','hide','idle','quiesce','owner','emergency'].includes(event))throw Error('未知服务事件')
        register(hooks,event,fn)
      },
      log(level,message,{trace='',scope='',detail=null}={}){
        if(!permissions.has('journal.write'))throw Error('未声明 journal.write')
        if(!['error','warn','info','debug'].includes(level))throw Error('未知日志级别')
        send({op:'log',level,message,trace,scope,detail,source:name})
      },
      tasks:{...tasks.api,start(info){
        if(reservation)throw Error('正在准备停用或重启')
        return tasks.api.start(info)
      }},tools:platform.tools,shortcuts:platform.shortcuts
    })
    if(typeof dispose==='function')cleanups.push(dispose)
    const ready={op:'ready',api:1,service:name}
    if(hello.ping===true)ready.ping=true
    frozen=hello.registration===1
    if(frozen)Object.assign(ready,{version,registration:registration(handlers,hooks)})
    started=true
    send(ready)
  }
  function release(id){
    if(!reservation||reservation.id!==id)return
    const {controller}=reservation
    reservation=undefined
    controller.abort()
  }
  async function dispatch({method,id,params,owner,delegation}){
    const controller=new AbortController()
    const {signal}=controller
    running.set(id,controller)
    try{
      let value
      const idle=()=>running.size===1&&tasks.idle()&&platform.idle()
      if(method==='runtime.quiesce'){
        // The release signal lives past a successful reply until this exact
        // reservation is cancelled, or the service lifetime ends.
        value=false
        if(!reservation&&idle()&&hooks.has('quiesce')){
          reservation={id,controller:new AbortController()}
          try{
            value=await hooks.get('quiesce')({signal:reservation.controller.signal})===true&&!signal.aborted&&idle()
          }finally{
            if(!value)release(id)
          }
        }
      }else if(method==='runtime.idle'){
        value=!reservation&&idle()&&(!hooks.has('idle')||await hooks.get('idle')()===true&&idle())
      }else if(method==='runtime.resume'){
        const resume=hooks.get('resume')
        if(!resume)throw Error('未注册后台恢复方法')
        value=await resume(params)
      }else if(['runtime.background','runtime.hide','runtime.owner'].includes(method)){
        value=await hooks.get(method.slice(8))?.(params)
      }else{
        if(reservation)throw Error('正在准备停用或重启')
        const fn=handlers.get(method.slice(name.length+1))
        if(!fn||!method.startsWith(name+'.'))throw Error('未知方法')
        const context={signal,owner,emit(topic,data){signal.throwIfAborted();emit(topic,data)}}
        if(typeof delegation==='string')context.delegate=()=>platform.delegate(id,delegation,signal)
        value=await fn(params,context)
      }
      if(!signal.aborted)send({id,value:value??null})
    }catch(error){
      if(!signal.aborted)send({id,error:{code:failures.get(error)??'service',detail:error?.message??String(error)}})
    }finally{running.delete(id)}
  }
  try{
    for await(const line of input){
      const msg=JSON.parse(line)
      if(!started){await init(msg);continue}
      if(msg.shutdown===true)break
      if(msg.cancel!=null){release(msg.cancel);running.get(msg.cancel)?.abort();continue}
      if(msg.rpc!=null){void platform.receive(msg);continue}
      if(msg.control!=null){void tasks.control(msg.run,msg.control);continue}
      if(msg.emergency===true){
        Promise.resolve().then(()=>hooks.get('emergency')?.()).catch(()=>console.error('急停处理失败'))
        continue
      }
      if(!Number.isSafeInteger(msg.id)||running.has(msg.id)||reservation?.id===msg.id||typeof msg.method!=='string')throw Error('无效服务请求')
      if(msg.method==='runtime.ping'){send({id:msg.id,value:true});continue}
      void dispatch(msg)
    }
  }finally{
    input.close()
    lifetime.abort()
    if(reservation)release(reservation.id)
    for(const controller of running.values())controller.abort()
    platform.close()
    for(const cleanup of cleanups.reverse()){
      try{await cleanup()}catch{process.exitCode=1}
    }
  }
}
