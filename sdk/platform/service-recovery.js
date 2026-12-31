import {request} from './protocol.js'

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
