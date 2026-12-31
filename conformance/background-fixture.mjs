import {copyFileSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'

// 每个服务进程以自身 PID 登记任务，重启服务无法冒充原任务继续运行。
export function installBackground(home){
  const provider=path.join(home,'plugins','example-service')
  mkdirSync(provider,{recursive:true})
  const doc=JSON.parse(readFileSync(new URL('../packs/examples/service-provider/plugin.json',import.meta.url)))
  const spec=doc.extensions['local.rmt.workbench'].runtimeService
  Object.assign(spec,{background:true,taskSource:'example-echo'})
  writeFileSync(path.join(provider,'plugin.json'),JSON.stringify(doc))
  copyFileSync(new URL('../sdk/service.mjs',import.meta.url),path.join(provider,'service.mjs'))
  writeFileSync(path.join(provider,'server.mjs'),`import {serve} from './service.mjs'
  await serve('echo',1,ctx=>{
    ctx.register('say',({text})=>({text}))
    ctx.on('background',()=>{ctx.tasks.start({id:String(process.pid),name:'离线传输验证',stop(){}})})
  })`)
  return doc.name
}
