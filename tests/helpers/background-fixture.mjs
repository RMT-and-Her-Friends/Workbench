import {copyFileSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'

// 每个服务进程以自身 PID 登记任务，重启服务无法冒充原任务继续运行。
export function installBackground(home){
  const provider=path.join(home,'plugins','example-service')
  mkdirSync(provider,{recursive:true})
  const doc=JSON.parse(readFileSync(new URL('../../packs/examples/service-provider/plugin.json',import.meta.url)))
  const settings=doc.extensions['local.rmt.workbench']
  settings.requires.capabilities=['services.bindings.v1','services.registration.v1']
  const spec=settings.runtimeService
  // say 是普通工作区方法，只有 query 明确公布为无界面查询。
  const line={type:'object',properties:{text:{type:'string'}},required:['text'],maxProperties:1}
  Object.assign(spec.contract,{publisher:'example.org',contractId:'echo',resume:true})
  spec.contract.operations.query={requires:['headless.query'],write:false,params:line,result:line}
  Object.assign(spec,{background:true,taskSource:'example-echo'})
  writeFileSync(path.join(provider,'plugin.json'),JSON.stringify(doc))
  copyFileSync(new URL('../../sdk/service.mjs',import.meta.url),path.join(provider,'service.mjs'))
  writeFileSync(path.join(provider,'server.mjs'),`import {serve} from './service.mjs'
  await serve('echo',1,ctx=>{
    ctx.register('say',({text})=>({text}))
    ctx.register('query',({text})=>({text:'已收到 '+text}))
    // 恢复原连接不重复启动首轮任务。
    ctx.on('resume',()=>{})
    ctx.on('background',()=>{ctx.tasks.start({id:String(process.pid),name:'离线传输验证',stop(){}})})
  })`)
  return doc.name
}
