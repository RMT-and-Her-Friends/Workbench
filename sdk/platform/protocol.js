import {serviceContract} from './service-contracts.js'
const platformWrites=new Set(['tools.revoke','tools.revokeConsent','plugins.storage.erase','plugins.storage.resumeErase','plugins.storage.write','plugins.storage.transfer','plugins.approvePending','plugins.declinePending','plugins.setEnabled','services.drain','services.bind','views.run','updates.uninstall','updates.restart','updates.install','updates.switchUI','updates.mounted','updates.rollbackPlugin','updates.rollbackUI','updates.resetUI','journal.clear','journal.configure','journal.export'])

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
window.rmtReceive = ({epoch:origin,id,value,error,event,data,providerStamp,providerActivation}) => {
  if (origin!==undefined && origin!==epoch) return
  if (event) {
    const message=new CustomEvent(event,{detail:data})
    if(providerStamp!==undefined)Object.defineProperty(message,'providerStamp',{value:providerStamp})
    if(providerActivation!==undefined)Object.defineProperty(message,'providerActivation',{value:providerActivation})
    runtimeEvents.dispatchEvent(message)
    return
  }
  const task = pending.get(id)
  if (!task) return
  pending.delete(id)
  clearTimeout(task.timer)
  if (error) {
    // A transport failure is not evidence that a dispatched write failed.
    // Keep explicit rejections, including notDispatched, distinguishable.
    const unknown=task.write&&['disconnected','hostTimeout','serviceTimeout','cancelled'].includes(error.code)
    task.reject(new Failure(unknown?'writeUnknown':error.code,error.detail))
  } else task.resolve(value)
}

window.rmtDisconnect = () => {
  for (const task of [...pending.values()])task.stop('disconnected')
}
window.addEventListener('pagehide',window.rmtDisconnect)

export function request(method,params=null,signal) {
  return new Promise((resolve,reject) => {
    signal?.throwIfAborted()
    const id = ++serial
    const service=method==='services.call'
    const policy=service?serviceContract(params.service,params.operation,params):{}
    const write=platformWrites.has(method)||policy.write||method==='services.recover'&&params?.action==='confirm'
    const timeout=['views.run','plugins.storage.erase','plugins.storage.resumeErase','plugins.storage.erasePreview'].includes(method)?615000:
      ['plugins.storage.transfer','plugins.approvePending','plugins.declinePending','plugins.setEnabled','tools.policy','services.bind','services.drain','services.recover'].includes(method)?120000:
      method.startsWith('updates.')||method.startsWith('journal.')&&method!=='journal.status'?120000:
      service?Math.max(100,Math.min(1800000,Number.isSafeInteger(params.timeout)&&params.timeout>=0?
        params.timeout:(policy.timeout??30000)))+500:20000
    const stop=code=>{
      if(!pending.has(id))return
      window.rmtReceive({id,error:{code}})
      if(service)try{window.rmtPost(JSON.stringify({epoch,id:0,method:'services.cancel',params:{id}}))}catch{}
    }
    const timer=setTimeout(()=>stop('hostTimeout'),timeout)
    const cancel=()=>stop('cancelled')
    signal?.addEventListener('abort',cancel,{once:true})
    const settle=fn=>v=>{signal?.removeEventListener('abort',cancel);fn(v)}
    pending.set(id,{resolve:settle(resolve),reject:settle(reject),timer,write,stop})
    try { window.rmtPost(JSON.stringify({epoch,id,method,params})) }
    catch (error) { clearTimeout(timer);pending.delete(id);settle(reject)(error) }
  })
}

export function exit() { window.rmtPost('close') }
