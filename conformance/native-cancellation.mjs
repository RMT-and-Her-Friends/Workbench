// Drive the shipped native service directly. No WebView, credentials or external endpoint.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {conversationWrites} from '../packs/chat/conversation-writes.js'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {root} from '../tools/test-scope.mjs'

const exe=path.resolve(root,process.env.CARGO_TARGET_DIR||'target',process.argv.includes('--release')?'release':'debug',
  'rmt-ai-service'+(process.platform==='win32'?'.exe':''))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-native-cancel-'))
const model='fixture'
let blocked,requests=0
const server=createServer(async(req,res)=>{
  for await(const chunk of req)void chunk
  requests++
  if(blocked){
    const pending=blocked
    blocked=null
    res.once('close',pending.closed.resolve)
    pending.started.resolve(req.url)
    return // Do not even send headers. Only a cancelled connection can finish.
  }
  res.writeHead(200,{'Content-Type':'application/json'})
  res.end(JSON.stringify(req.method==='GET'?{data:[{id:model}]}:
    {model,choices:[{index:0,finish_reason:'stop',message:{role:'assistant',content:'ok'}}]}))
})
async function within(label,promise,ms=4000){
  let timer
  try{
    return await Promise.race([promise,new Promise((_,reject)=>{
      timer=setTimeout(()=>reject(new Error('Timed out waiting for '+label)),ms)
    })])
  }finally{clearTimeout(timer)}
}

let child,exited
try{
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const base='http://127.0.0.1:'+server.address().port+'/v1'
  const pending=new Map()
  let serial=0
  const send=value=>child.stdin.write(JSON.stringify(value)+'\n')
  function call(method,params){
    const id=++serial
    const reply=new Promise(resolve=>pending.set(id,resolve))
    send({epoch:'runtime',id,method,params})
    return {id,reply}
  }
  async function connect(){
    child=spawn(exe,['--serve'],{cwd:home,windowsHide:true,stdio:['pipe','pipe','inherit'],
      env:{SystemRoot:process.env.SystemRoot,TEMP:home,TMP:home,TMPDIR:home,
        RMT_INPUT_BASE_URL:base,RMT_INPUT_MODEL:model,RMT_INPUT_API_KEY:''}})
    exited=once(child,'close')
    await once(child,'spawn')
    const ready=Promise.withResolvers()
    createInterface({input:child.stdout}).on('line',line=>{
      const v=JSON.parse(line)
      if(v.op==='ready')ready.resolve(v)
      if(v.epoch==='runtime'&&pending.has(v.id)){
        pending.get(v.id)(v)
        pending.delete(v.id)
      }
    })
    send({api:1,service:'ai',version:1,registration:1,providerStamp:'b'.repeat(64),
      permissions:['data.private','service.inputs'],storage:{version:1,id:'c'.repeat(64),directory:home}})
    assert.equal((await within('ready',ready.promise)).service,'ai')
  }
  async function disconnect(){
    send({shutdown:true})
    child.stdin.end()
    assert.deepEqual(await within('shutdown',exited),[0,null])
    assert.equal(pending.size,0)
  }
  await connect()
  for(const [method,url] of [['ai.complete','/v1/chat/completions'],['ai.models','/v1/models']]){
    const {started,closed}=blocked={started:Promise.withResolvers(),closed:Promise.withResolvers()}
    const params={id:randomUUID(),model,base,prompt:'local-only'}
    const job=call(method,params)
    assert.equal(await within(method+' request',started.promise),url)
    const start=performance.now()
    send({cancel:job.id})
    const [answer]=await within(method+' cancellation',Promise.all([job.reply,closed.promise]))
    assert.match(answer.error?.detail??'',/取消/)
    const elapsed=Math.round(performance.now()-start)
    send({cancel:job.id}) // A delayed duplicate must not stop the next request.
    const next=await within(method+' recovery',call(method,params).reply)
    assert.deepEqual(next.value,method==='ai.complete'?{text:'ok'}:[model],next.error?.detail)
    console.log('PASS '+method+' cancelled in '+elapsed+' ms, socket closed, next request succeeded')
  }
  assert.equal(requests,4)
  const id=randomUUID(),chatFile=path.join(home,'ai','chats',id+'.json')
  await mkdir(path.dirname(chatFile),{recursive:true})
  await writeFile(chatFile,JSON.stringify({id,title:'first',created:1,updated:2,messages:[
    {role:'user',content:'question'},{role:'assistant',content:'answer',model,status:'done'}
  ]}))
  async function request(method,params){
    const result=await within(method,call(method,params).reply)
    if(result.error)throw Object.assign(Error(result.error.detail),result.error)
    return result.value
  }
  const initial=await request('ai.read',{id}),chat=structuredClone(initial)
  const puts=[],checks=[]
  const writer=conversationWrites({
    uuid:randomUUID,record:value=>value,blocked:()=>false,report:assert.fail,
    async request(method,params){
      const result=await request(method,params)
      if(method==='ai.put'){
        puts.push(params.operationId)
        if(puts.length===2){
          // The bytes have been published, but this process will never
          // deliver the write receipt or answer the subsequent query.
          await disconnect()
          await connect()
        }
        throw Object.assign(Error('lost reply'),{code:'writeUnknown'})
      }
      if(method==='ai.writeStatus')checks.push(result.state)
      return result
    }
  })
  for(const title of ['acknowledged','after restart']){
    chat.title=title
    assert.ok(await writer.save(chat))
    assert.deepEqual(await request('ai.read',{id}),chat)
    assert.equal(Object.hasOwn(JSON.parse(await readFile(chatFile,'utf8')),'operationId'),false)
  }
  assert.deepEqual(checks,['committed','committed'])
  assert.equal(puts.length,2)
  const operationId=randomUUID()
  await assert.rejects(request('ai.put',{...initial,operationId}),{code:'chatConflict'})
  const failure=await request('ai.writeStatus',{operationId})
  assert.equal(failure.state,'failed')
  assert.equal(failure.code,'chatConflict')
  assert.deepEqual(await request('ai.read',{id}),chat)
  console.log('PASS chat writer with native receipts, service restart, disk confirmation and stale-revision rejection')
  await disconnect()
}finally{
  if(child?.pid&&child.exitCode===null&&child.signalCode===null){
    child.kill()
    await exited
  }
  server.close()
  server.closeAllConnections()
  await rm(home,{recursive:true,force:true,maxRetries:4})
}
