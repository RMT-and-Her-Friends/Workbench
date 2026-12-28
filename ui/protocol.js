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

export function request(method,params=null) {
  return new Promise((resolve,reject) => {
    const id = ++serial
    const write = ['views.run','macro.permission','updates.uninstall','updates.restart','updates.install','updates.rollbackPlugin','updates.rollbackUI','updates.resetUI','ai.put','ai.delete','ai.configure','macro.put','macro.restore','macro.exportAction','macro.exportPackage','macro.importPackage','journal.clear','journal.configure','journal.export'].includes(method)
    const timeout = ['ai.organize','ai.repair','ai.editMacro'].includes(method) ? 615000 : ['macro.image','macro.file'].includes(method) ? 600000 : method === 'ai.models' ? 45000 : (method.startsWith('journal.') && method!=='journal.status' || ['macro.exportAction','macro.exportPackage','macro.importPackage','macro.prepareImages'].includes(method)) ? 120000 : 20000
    const timer = setTimeout(() => window.rmtReceive({id,error:{code:write?'writeUnknown':'hostTimeout'}}),
      method==='views.run'?615000:method.startsWith('updates.')?120000:timeout)
    pending.set(id,{resolve,reject,timer,write})
    try { window.rmtPost(JSON.stringify({epoch,id,method,params})) }
    catch (error) { clearTimeout(timer);pending.delete(id);reject(error) }
  })
}

export function exit() { window.rmtPost('close') }
