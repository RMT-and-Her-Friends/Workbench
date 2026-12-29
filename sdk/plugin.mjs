// SPDX-License-Identifier: MPL-2.0
// Node stdio adapter. The host owns the connection, the plugin owns its jobs.
import {readFile} from 'node:fs/promises'
import {createInterface} from 'node:readline'
import {createTasks} from './tasks.mjs'

export async function servePlugin(entry,activate){
  const manifest=JSON.parse(await readFile(new URL('./plugin.json',entry),'utf8'))
  const {name,version}=manifest
  const declared=manifest.extensions?.['local.rmt.workbench']?.contributes?.tools??[]
  const handlers=new Map(),cleanup=[],controller=new AbortController()
  const send=message=>process.stdout.write(JSON.stringify(message)+'\n')
  const tasks=createTasks(send)
  const ctx={id:name,signal:controller.signal,onDispose:fn=>cleanup.push(fn),
    tasks:{start:tasks.start},
    tools:{register(id,handler){
      if(typeof handler!=='function'||handlers.has(id)||!declared.some(t=>t.name===id))
        throw new Error('工具未声明或重复 '+id)
      handlers.set(id,handler)
    }}}
  async function dispatch({method,params,id}){
    const reply={jsonrpc:'2.0',id}
    if(method==='initialize')reply.result={protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name,version}}
    else if(method==='ping')reply.result={}
    else if(method==='tools/list')reply.result={tools:declared.filter(t=>handlers.has(t.name))}
    else if(method==='tools/call'&&handlers.has(params?.name)){
      try{
        const result=await handlers.get(params.name)(params.arguments??{})
        reply.result=typeof result==='string'?{content:[{type:'text',text:result}]}:result
      }catch{
        reply.result={isError:true,content:[{type:'text',text:'插件工具执行失败。'}]}
      }
    }else reply.error={code:-32601,message:'Method not found'}
    if(!controller.signal.aborted)send(reply)
  }
  try{
    const dispose=await activate(ctx)
    if(typeof dispose==='function')cleanup.push(dispose)
    for await(const line of createInterface({input:process.stdin})){
      const message=JSON.parse(line)
      if(tasks.handle(message)||message.id===undefined)continue
      // While a tool is pending the connection must still accept task control.
      void dispatch(message)
    }
  }finally{
    controller.abort()
    for(const fn of cleanup.reverse()){
      try{await fn()}catch{process.exitCode=1}
    }
  }
}
