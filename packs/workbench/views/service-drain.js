import {h} from '../../../sdk/platform/dom.js'
import {request} from '../../../sdk/platform/protocol.js'
import {processImpact} from './service-health.js'

const stale='等待记录或服务已变化，请刷新状态。'
const state={
  preparing:'正在请求所有服务暂停接收新工作。',
  waiting:'正在等待已接纳的工作结束。原任务仍可停止。',
  ready:'已有工作已结束。请核对保存结果，再完成停用。',
  closing:'正在确认进程退出和任务收尾。请稍候。',
  closed:'原进程已退出。请核对中断任务和待确认的写入，再完成停用。'
}

export function drainPlan(group){
  const anchor=group.find(s=>s.drain?.service===s.name)??group.find(s=>s.canDrain)
  if(!anchor)return
  const {plugin:name,stamp,activationId,name:service,health,drain}=anchor
  const instance=drain?.instance??health.instance
  const base={name,stamp,activationId,service,instance}
  const send=(action,waitId,ticket)=>request('services.drain',{...base,action,waitId,ticket})
  return {
    phase:drain?.phase,waitId:drain?.waitId,
    begin:()=>send('begin'),
    cancel:id=>send('cancel',id),
    extend:id=>send('extend',id),
    async prepare(id){
      const {ticket,affected}=await send('prepareForce',id)
      const cancel=()=>send('cancelForce',id,ticket)
      if(!Array.isArray(affected)||!affected.some(m=>m.instance===instance&&m.service===service)){
        await cancel()
        throw Error(stale)
      }
      return {cancel,affected,confirm:()=>send('confirm',id,ticket)}
    },
    async read(id){
      const rows=(await request('services.list',{reviewPlugin:name})).filter(s=>s.plugin===name)
      const active=rows.find(s=>s.name===service)
      if(!active||active.stamp!==stamp||active.activationId!==activationId||
        active.drain?.instance!==instance||active.drain?.waitId!==id)throw Error(stale)
      const affected=rows.map(({name:service,version,registration,health:h})=>({
        service,version,instance:h.instance,rejected:registration==='rejected',
        unresponsive:h.status==='unresponsive',calls:h.calls??0,tasks:h.tasks??[]
      }))
      return {...active.drain,affected,blocked:active.drain.phase==='unconfirmed'||rows.some(s=>s.health.status==='unconfirmed')}
    }
  }
}

// A view observes one host-owned wait. Leaving the dialog only detaches
// the observer. Never turn a poll, a failed read or a timeout into a write.
export async function waitPanel({plan,id,title,action,back,cancel,extend,force,finish,visible,update}){
  const summary=h('p',''),detail=h('div',''),choices=h('div','update-buttons')
  const panel=h('section','',title,summary,detail,
    h('p','',update?'关闭窗口会放弃更新包，停用等待仍保留。要恢复接收工作，请取消更新。':
      '关闭此窗口不会取消等待。完成停用前，插件仍保持启用。'),choices)
  panel.dataset.role='updates-drain-panel'
  let lastImpact,lastState
  function paint({phase,timedOut,affected,blocked}){
    const scope=JSON.stringify([affected,phase,blocked])
    if(scope!==lastImpact){
      lastImpact=scope
      detail.replaceChildren(processImpact({affected},'waiting'))
      if(update&&!blocked&&phase==='waiting'){
        for(const {service,tasks} of affected){
          for(const task of tasks){
            const button=action('stop-task','停止 '+service+' · '+task.name,()=>update.stop(task.id))
            button.dataset.task=task.id
            detail.append(h('div','update-row',h('div','','任务 '+task.id),button))
          }
        }
      }
    }
    const current=[phase,timedOut,blocked].join('/')
    if(lastState===current)return
    lastState=current
    panel.dataset.phase=phase
    summary.textContent=blocked?'无法核实原进程组已退出，任务结果未知。请完全退出工作台后再核对。':
      timedOut?'等待已超过 30 秒。可以继续等待，也可以核对影响后强制结束。':
      update&&phase==='ready'?'在途工作已收尾。请核对任务结果，确认后才更新。':
      update&&phase==='closed'?'原进程已退出，未确认的任务可能中断或结果未知。请先核对历史和写入。':state[phase]
    summary.className=blocked||timedOut||phase==='closed'?'update-warning':''
    choices.replaceChildren()
    if(!update)choices.append(action('back','返回',back))
    if(phase!=='closing')choices.append(action('drain-cancel',update?'取消更新':'取消等待',cancel))
    if(blocked)return
    if(timedOut)choices.append(action('drain-extend','继续等待',extend,true),action('drain-force','核对强制结束',force))
    if(phase==='ready'||phase==='closed')choices.append(action('drain-finish',update?'核对更新':'完成停用',finish,true))
  }
  async function poll(){
    if(!visible(panel))return
    try{
      const snapshot=await plan.read(id)
      if(!visible(panel))return
      paint(snapshot)
      setTimeout(poll,750)
    }catch(error){
      if(!visible(panel))return
      summary.textContent=error.detail||error.message||stale
      summary.className='update-warning'
      choices.replaceChildren(action('back','返回并刷新',back))
    }
  }
  paint(await plan.read(id))
  setTimeout(poll,750)
  return panel
}
