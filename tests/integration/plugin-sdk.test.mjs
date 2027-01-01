import test from 'node:test'
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {copyFileSync,mkdtempSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'

const definition={name:'unique_lines',inputSchema:{type:'object',required:['text'],
  properties:{text:{type:'string',minLength:1,maxLength:8}},additionalProperties:false}}
const manifest={name:'sample',version:'1.0.0',extensions:{'local.rmt.workbench':{
  contributes:{tools:[definition,{...definition,name:'unavailable'}]}}}}

// Run in a standalone project with just the two SDK modules next to the entry.
function activate(ctx){
  const pending=new Map()
  ctx.tools.register('unique_lines',({text},{signal})=>{
    if(text==='fail')throw Error('private details')
    if(text==='invalid')return {content:[],structuredContent:{value:1n}}
    if(text==='bad')return {content:[{type:'text',text:null}]}
    if(text==='wait'||text==='hold'){
      pending.set(text,signal)
      return new Promise(resolve=>signal.addEventListener('abort',()=>resolve('too late'),{once:true}))
    }
    if(text==='check')return JSON.stringify([ctx.signal.aborted,...Array.from(pending.values(),s=>s.aborted)])
    return [...new Set(text.split('\n'))].join('\n')
  })
  ctx.onDispose(()=>console.error('disposed',ctx.signal.aborted,...Array.from(pending.values(),s=>s.aborted)))
  return async()=>{
    await new Promise(resolve=>setImmediate(resolve))
    console.error('released')
  }
}

function run(requests,demo=false){
  const cwd=mkdtempSync(path.join(tmpdir(),'plugin-sdk-'))
  try{
    for(const file of ['plugin.mjs','tasks.mjs'])
      copyFileSync(new URL('../../sdk/'+file,import.meta.url),path.join(cwd,file))
    if(demo){
      for(const file of ['plugin.json','server.mjs'])
        copyFileSync(new URL('../../packs/examples/task-demo/'+file,import.meta.url),path.join(cwd,file))
    }else{
      writeFileSync(path.join(cwd,'plugin.json'),JSON.stringify(manifest))
      writeFileSync(path.join(cwd,'server.mjs'),
        "import {servePlugin} from './plugin.mjs'\n"+activate+"\nawait servePlugin(import.meta.url,activate)\n")
    }
    const messages=[{id:0,method:'initialize'},{method:'notifications/initialized'},...requests]
    const input=messages.map(m=>typeof m==='string'?m:JSON.stringify({jsonrpc:'2.0',...m})).join('\n')+'\n'
    const child=spawnSync(process.execPath,['server.mjs'],{cwd,input,encoding:'utf8',timeout:5000})
    assert.equal(child.status,0,child.error?.message??child.stderr)
    const [hello,...replies]=child.stdout.trim().split('\n').map(line=>JSON.parse(line))
    assert.equal(hello.id,0)
    assert.equal(hello.result.serverInfo.name,demo?'task-demo':manifest.name)
    return {replies,log:child.stderr.trim().split(/\r?\n/)}
  }finally{
    rmSync(cwd,{recursive:true,force:true})
  }
}

const call=(id,text)=>({id,method:'tools/call',params:{name:'unique_lines',arguments:{text}}})
const cancel=requestId=>({method:'notifications/cancelled',params:{requestId}})

test('only registered tools run and a bad request or handler result leaves the next call usable',()=>{
  const {replies}=run([
    {id:1,method:'tools/list'},{id:2,method:'tools/call',params:{name:'unavailable'}},
    '{','null',{id:3,method:'unknown'},{id:4,method:'tools/call',params:{name:'unique_lines',arguments:[]}},
    call(5,undefined),call(6,42),call(7,''),call(8,'123456789'),
    {id:9,method:'tools/call',params:{name:'unique_lines',arguments:{text:'a',extra:1}}},
    call(10,'fail'),call(11,'invalid'),call(12,'bad'),call(13,'🐇\n兔\n🐇\n兔')
  ])
  assert.deepEqual(replies[0].result.tools,[definition])
  assert.deepEqual(replies.slice(1,6).map(r=>[r.id,r.error.code]),
    [[2,-32602],[null,-32700],[null,-32600],[3,-32601],[4,-32602]])
  assert.deepEqual(replies.slice(6).map(r=>r.id),[5,6,7,8,9,10,11,12,13])
  for(const r of replies.slice(6,-1))assert.equal(r.result.isError,true)
  assert.doesNotMatch(JSON.stringify(replies),/private details/)
  assert.deepEqual(replies.at(-1).result.content,[{type:'text',text:'🐇\n兔'}])
})

test('cancellation matches the exact request, then disconnect aborts remaining work before disposal',()=>{
  const {replies,log}=run([call(1,'wait'),call('1','hold'),cancel('other'),cancel(1),cancel(1),
    call(2,'check'),call(3,'x\nx'),{id:4,method:'ping'}])
  assert.deepEqual(replies.map(r=>r.id),[2,3,4])
  assert.equal(replies[0].result.content[0].text,'[false,true,false]')
  assert.equal(replies[1].result.content[0].text,'x')
  assert.deepEqual(log,['released','disposed true true true'])
})

test('task-demo still reports two independent tasks, returns a tool error and releases its timers',()=>{
  const start=id=>({id,method:'tools/call',params:{name:'start_demo'}})
  const {replies}=run([start(1),start(2)],true)
  const [a,b,started,busy]=replies
  for(const report of [a,b]){
    assert.equal(report.method,'notifications/rmt/tasks/report')
    assert.equal(report.params.op,'start')
  }
  assert.notEqual(a.params.id,b.params.id)
  assert.equal(started.id,1)
  assert.equal(started.result.content[0].type,'text')
  assert.equal(busy.id,2)
  assert.equal(busy.result.isError,true)
})
