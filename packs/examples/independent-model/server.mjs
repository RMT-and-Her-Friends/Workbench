// A standalone implementation of the one-shot subset of ai v1.
// No official service, chat history, credentials, model or network required.
import {serve} from './service.mjs'
import {setTimeout as delay} from 'node:timers/promises'

const target={base:'local://example',model:'offline-demo'}
const draft={
  summary:'离线演示草稿，未使用模型或外部服务。',
  files:{
    'layout.html':'<main><h1>离线演示</h1><output></output></main>',
    'main.js':"export function activate(ctx){document.querySelector('output').textContent=ctx.id}"
  }
}

await serve('ai',1,ctx=>{
  const active=new Map()
  ctx.register('assistance',()=>target)
  ctx.register('complete',async({id,base,model,prompt},{signal})=>{
    if(base!==target.base||model!==target.model)throw Error('模型已更换，请刷新。')
    if(typeof id!=='string'||!id||id.length>128||active.has(id))throw Error('请求编号无效或已使用。')
    if(typeof prompt!=='string'||!prompt.trim()||Buffer.byteLength(prompt)>400*1024)
      throw Error('请输入不超过 400 KiB 的生成要求。')
    if(active.size>=4)throw Error('当前请求较多，请稍后重试。')
    const job=new AbortController()
    active.set(id,job)
    try{
      await delay(800,undefined,{signal:AbortSignal.any([signal,job.signal])})
      return {text:JSON.stringify(draft)}
    }finally{active.delete(id)}
  })
  ctx.register('cancelComplete',({id})=>{active.get(id)?.abort()})
})
