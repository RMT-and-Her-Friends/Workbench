// SPDX-License-Identifier: MPL-2.0
// Node stdio adapter. The host owns the connection, the plugin owns its jobs.
import {readFile} from 'node:fs/promises'
import {createInterface} from 'node:readline'
import {createTasks} from './tasks.mjs'

const object=value=>value!==null&&typeof value==='object'&&!Array.isArray(value)
const textResult=text=>({content:[{type:'text',text}]})

function toolResult(value){
  if(typeof value==='string')return textResult(value)
  if(!Array.isArray(value?.content)||value.content.some(block=>typeof block?.type!=='string'||
    (block.type==='text'&&typeof block.text!=='string'))||
    (value.isError!==undefined&&typeof value.isError!=='boolean')||
    (value.structuredContent!==undefined&&!object(value.structuredContent)))
    throw TypeError('无效的工具结果')
  return value
}

// Check the common flat fields used by the starter tools. The handler still
// owns any domain rules and richer schema constraints.
function accepts({required=[],properties={},additionalProperties},args){
  if(!required.every(key=>Object.hasOwn(args,key)))return false
  return Object.entries(args).every(([key,value])=>{
    if(!Object.hasOwn(properties,key))return additionalProperties!==false
    const {type,minLength=0,maxLength=Infinity}=properties[key]
    if(type==='string'){
      if(typeof value!=='string')return false
      const size=[...value].length
      return size>=minLength&&size<=maxLength
    }
    if(type==='integer')return Number.isInteger(value)
    if(type==='number')return Number.isFinite(value)
    if(type==='boolean')return typeof value==='boolean'
    if(type==='object')return object(value)
    if(type==='array')return Array.isArray(value)
    if(type==='null')return value===null
    return true
  })
}

export async function servePlugin(entry,activate){
  const manifest=JSON.parse(await readFile(new URL('./plugin.json',entry),'utf8'))
  const {name,version}=manifest
  const declared=manifest.extensions?.['local.rmt.workbench']?.contributes?.tools??[]
  const handlers=new Map(),running=new Map(),cleanup=[],controller=new AbortController()
  const send=message=>!controller.signal.aborted&&process.stdout.write(JSON.stringify(message)+'\n')
  const fail=(id,code,message)=>send({jsonrpc:'2.0',id,error:{code,message}})
  const tasks=createTasks(send)
  const ctx={id:name,signal:controller.signal,onDispose:fn=>cleanup.push(fn),
    tasks:{start:tasks.start},
    tools:{register(id,handler){
      const tools=declared.filter(t=>t.name===id)
      if(typeof id!=='string'||!id||typeof handler!=='function'||handlers.has(id)||tools.length!==1)
        throw new Error('工具未声明或重复 '+id)
      if(tools[0].inputSchema?.type!=='object')throw new Error('工具输入声明无效 '+id)
      handlers.set(id,{handler,schema:tools[0].inputSchema})
    }}}
  async function dispatch({method,params,id}){
    const reply={jsonrpc:'2.0',id}
    if(method==='initialize')reply.result={protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name,version}}
    else if(method==='ping')reply.result={}
    else if(method==='tools/list')reply.result={tools:declared.filter(t=>handlers.has(t.name))}
    else if(method==='tools/call'){
      const tool=handlers.get(params?.name)
      if(!tool)return fail(id,-32602,'Unknown tool')
      const {arguments:args={}}=params
      if(!object(args))return fail(id,-32602,'Invalid params')
      const request=new AbortController()
      running.set(id,request)
      try{
        if(!accepts(tool.schema,args))
          return send({...reply,result:{...textResult('请按工具声明检查输入参数。'),isError:true}})
        const result=await tool.handler(args,{signal:request.signal})
        if(request.signal.aborted)return
        reply.result=toolResult(result)
        send(reply)
      }catch{
        if(!request.signal.aborted)
          send({...reply,result:{...textResult('插件工具执行失败。'),isError:true}})
      }finally{
        if(running.get(id)===request)running.delete(id)
      }
      return
    }else return fail(id,-32601,'Method not found')
    send(reply)
  }
  try{
    const dispose=await activate(ctx)
    if(typeof dispose==='function')cleanup.push(dispose)
    for await(const line of createInterface({input:process.stdin})){
      let message
      try{message=JSON.parse(line)}catch{fail(null,-32700,'Parse error');continue}
      const {method,params,id}=message??{}
      if(message?.jsonrpc!=='2.0'||typeof method!=='string'||running.has(id)||
        (id!==undefined&&typeof id!=='string'&&!Number.isSafeInteger(id))){
        fail(null,-32600,'Invalid Request')
        continue
      }
      if(id===undefined){
        if(method==='notifications/cancelled'){
          const request=running.get(params?.requestId)
          running.delete(params?.requestId)
          request?.abort()
        }else tasks.handle(message)
        continue
      }
      if(params!==undefined&&!object(params)){fail(id,-32602,'Invalid params');continue}
      // While a tool is pending the connection must still accept task control.
      void dispatch(message)
    }
  }finally{
    controller.abort()
    for(const request of running.values())request.abort()
    for(const fn of cleanup.reverse()){
      try{await fn()}catch{process.exitCode=1}
    }
  }
}
