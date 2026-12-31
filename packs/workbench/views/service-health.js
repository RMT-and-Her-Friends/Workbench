import {h} from '../../../sdk/platform/dom.js'
import {request} from '../../../sdk/platform/protocol.js'

const states={
  dormant:'按需启动',starting:'正在连接',available:'响应正常',busy:'忙碌',
  checking:'正在检查响应',unresponsive:'持续无响应，已暂停新请求',
  disconnected:'连接已断开，正在回收进程',terminated:'已确认退出',
  unconfirmed:'无法核实进程组退出，请完全退出工作台后重试',
  awaitingConfirmation:'等待确认',draining:'正在关闭原实例',recovering:'重新连接中',manual:'需要人工处理'
}
const causes={
  handshakeRejected:'握手不匹配',handshakeTimeout:'握手超时',handshakeClosed:'握手期间断开',
  invalidResult:'返回结果不符合服务契约',invalidEvent:'事件不符合服务契约',
  invalidFrame:'响应格式不正确',transportClosed:'通信中断',startupFailed:'启动失败',
  initialization:'后台初始化超时',control:'控制请求超时',response:'调用超时'
}
const ago=ms=>ms<1000?'刚刚':Math.floor(ms/1000)+' 秒前'
const line=(text,warn=false)=>h('small',warn?'update-warning':'',text)

export function describe(service){
  const {health:d,name,background}=service
  const result=[line(name+' · '+[states[d.status],states[d.recovery]].filter(Boolean).join(' · '),
    ['unresponsive','unconfirmed','disconnected','terminated'].includes(d.status)||d.recovery==='manual')]
  const priority={pending:'等待优先停止回执',received:'已接收优先停止，请核对最终任务状态',
    failed:'优先停止处理失败',unconfirmed:'优先停止未收到回执',legacy:'此服务未提供优先停止回执'}
  if(priority[d.priorityStop])result.push(line(priority[d.priorityStop],!['pending','received'].includes(d.priorityStop)))
  const evidence={legacy:'旧协议，仅能核对清单',verified:'已核对版本、契约和注册方法',declared:'尚未核对进程注册',rejected:'服务注册不符合声明'}
  if(evidence[service.registration])result.push(line(evidence[service.registration],service.registration==='rejected'))
  if(service.startupIssue)result.push(line(service.startupIssue,true))
  // Uncertain outcomes belong to the installation even between connections.
  if(d.unknownWrites||d.moreUnknown){
    const count=d.moreUnknown?(d.unknownWrites?'至少 '+d.unknownWrites+' 个':''):d.unknownWrites+' 个'
    result.push(line('最近半小时有 '+count+'写入待核对，请保留草稿。',true))
  }
  if(!d.instance)return result
  const actions=[d.runs+' 个运行',d.calls+' 个请求']
  if(d.lastResponseMs!=null)actions.push('上次响应在'+ago(d.lastResponseMs))
  if(d.lastTimeout)actions.push(ago(d.lastTimeout.ageMs)+(causes[d.lastTimeout.kind]||'超时'))
  result.push(line(actions.join(' · ')))
  if(background==='failed')result.push(line('后台初始化或恢复失败，请核对原任务后再恢复服务。',true))
  if(background==='resuming')result.push(line('正在等待后台恢复确认。'))
  if(background==='manual')result.push(line('后台初始化需要人工处理。请先核对上次操作结果。',true))
  if(d.reason)result.push(line(causes[d.reason]||'连接失败',true))
  if(d.diagnostics.length)result.push(line('最近的诊断 · '+[...new Set(d.diagnostics)].join('、'),true))
  return result
}

export function recoveryPlan(service){
  const {name,stamp,health:{instance,phase,recovery}}=service
  if(service.drain||!instance||recovery&&recovery!=='manual')return
  const base={service:name,stamp,instance}
  const send=(action,ticket)=>request('services.recover',{...base,action,ticket})
  if(phase==='terminated'&&recovery==='manual'){
    return {label:'重试连接',retry:()=>send('retry')}
  }
  if(phase!=='online')return
  return {
    label:'检查并恢复',
    async prepare(){
      const {ticket,force,health,affected}=await send('prepare')
      if(!Array.isArray(affected)||!affected.some(m=>m.instance===instance&&m.service===name)){
        await send('cancel',ticket)
        throw Error('未能核对本次恢复的影响范围，请刷新服务状态。')
      }
      return {
        service:{...service,health},force,affected,
        cancel:()=>send('cancel',ticket),
        confirm:()=>send('confirm',ticket)
      }
    }
  }
}

export function processImpact({affected},purpose='recovery'){
  const section=h('section','update-impact',h('strong','',
    purpose==='waiting'?'本次停用范围':
    purpose==='termination'?'强制结束将中断以下服务的全部工作':
    affected.length===1?'本次重启的服务':'共用同一进程，将一并重启的服务（'+affected.length+'）'))
  section.dataset.role=purpose+'-impact'
  for(const {service,version,instance,unresponsive,rejected,calls,tasks} of affected){
    const title=service+' v'+version+(instance?' · 实例 '+instance.slice(0,12):'')
    const state=rejected?'注册未通过':unresponsive?'持续无响应':''
    const row=h('div','update-owner',h('bdi','',title),
      line([state,tasks.length+' 个运行',calls+' 个请求'].filter(Boolean).join(' · '),unresponsive))
    row.dataset.service=service
    for(const {id,name} of tasks){
      row.append(h('div','update-warning',h('bdi','',name),' · 任务 ',h('bdi','',id)))
    }
    section.append(row)
  }
  return section
}
