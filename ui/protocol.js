import {serviceContract} from './service-contracts.js'
const platformWrites=new Set(['views.run','updates.uninstall','updates.restart','updates.install','updates.rollbackPlugin','updates.rollbackUI','updates.resetUI','journal.clear','journal.configure','journal.export'])

const pending = new Map()
let serial = 0
const epoch = Array.from(crypto.getRandomValues(new Uint32Array(4))).join('-')

export class Failure extends Error {
  constructor(code,detail) {
    super(code)
    this.code = code
    this.detail = detail
  }
}

export const runtimeEvents = new EventTarget()
window.rmtReceive = ({epoch:origin,id,value,error,event,data}) => {
  if (origin!==undefined && origin!==epoch) return
  if (event) {
    runtimeEvents.dispatchEvent(new CustomEvent(event,{detail:data}))
    return
  }
  const task = pending.get(id)
  if (!task) return
  pending.delete(id)
  clearTimeout(task.timer)
  if (error) task.reject(new Failure(error.code,error.detail))
  else task.resolve(value)
}

window.rmtDisconnect = () => {
  for (const [id,task] of pending)
    window.rmtReceive({id,error:{code:task.write?'writeUnknown':'disconnected'}})
}
window.addEventListener('pagehide',window.rmtDisconnect)

export function request(method,params=null,signal) {
  return new Promise((resolve,reject) => {
    const id = ++serial
    const service=method==='services.call'
    const policy=service?serviceContract(params.service,params.operation):{}
    const write=platformWrites.has(method)||policy.write
    const timeout=method==='views.run'?615000:
      ['plugins.setEnabled','tools.policy'].includes(method)?120000:
      method.startsWith('updates.')||method.startsWith('journal.')&&method!=='journal.status'?120000:
      policy.timeout??(service?30500:20000)
    const timer=setTimeout(()=>window.rmtReceive({id,error:{code:write?'writeUnknown':'hostTimeout'}}),
      service&&params.timeout?params.timeout+500:timeout)
    const cancel=()=>{
      if(!pending.has(id))return
      window.rmtReceive({id,error:{code:'cancelled'}})
      window.rmtPost(JSON.stringify({epoch,id:0,method:'services.cancel',params:{id}}))
    }
    signal?.addEventListener('abort',cancel,{once:true})
    const settle=fn=>v=>{signal?.removeEventListener('abort',cancel);fn(v)}
    pending.set(id,{resolve:settle(resolve),reject:settle(reject),timer,write})
    try { window.rmtPost(JSON.stringify({epoch,id,method,params})) }
    catch (error) { clearTimeout(timer);pending.delete(id);reject(error) }
  })
}

export function exit() { window.rmtPost('close') }
