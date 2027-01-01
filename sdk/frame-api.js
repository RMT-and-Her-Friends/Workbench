// Public workspace bridge. All outbound methods use the activation port.
export class Failure extends Error {
  constructor(code,detail){super(code);this.code=code;this.detail=detail}
}
export const runtimeEvents=new EventTarget()
let send,client,manifest,current
export function publishCatalog(detail){
  if(!detail||detail.toolsReady===false||current&&current.catalogRevision>=detail.catalogRevision)return
  current=detail
  runtimeEvents.dispatchEvent(new CustomEvent('catalog',{detail}))
}
export function connect(ctx,spec,call){
  send=call
  client=ctx
  manifest=spec
}
export const openPluginUpdates=()=>send('manager')
export const reviewDisable=()=>{openPluginUpdates();return true}
export const changePlugin=async()=>{await openPluginUpdates();return current}
export function listen(target,topic,fn,opts){
  target.addEventListener(topic,fn,{...typeof opts==='boolean'?{capture:opts}:opts,signal:client.signal})
  if(target===runtimeEvents&&topic==='catalog'&&current)fn({detail:current})
}
export async function request(method,params,options){
  if(['tools.catalog','tools.policy','plugins.refresh','tools.sessionPreview','tools.consents','tools.revokeConsent'].includes(method))
    return send('tools',method,params)
  const [id,op]=method.split('.')
  const version=manifest.requiresServices?.[id]??manifest.uses?.[id]
  return client.services.call(id,version,op,params,options)
}
