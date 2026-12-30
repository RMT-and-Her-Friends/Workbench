// The same faulty provider is reached through both packaged services.
// Count actual rows, model requests and persisted attempts independently.
import {fixtureData,macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {installWriter} from './fixtures/writer-package.mjs'
import {getTargets,launch,promptMacroTools,setValue,trustFixtureMacro,until} from './windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-operation-evidence-'))
const legacyLibrary=path.join(home,'macros','library.json')
const original=JSON.stringify({version:1,items:[]})
const rows=()=>readFile(path.join(fixtureData(home,'writer'),'rows'),'utf8')
const model='operation-test'
let app,page,tool,providerFailure,turns=0
const server=createServer(async(req,res)=>{
  try{
    assert.equal(++turns,1,'there must be no automatic follow-up request')
    assert.equal(req.method,'POST')
    assert.equal(req.url,'/v1/chat/completions')
    const chunks=[]
    for await(const chunk of req)chunks.push(chunk)
    const body=JSON.parse(Buffer.concat(chunks))
    assert.equal(body.model,model)
    assert.deepEqual(body.tools.map(t=>t.function.name),[tool.name])
    const tool_calls=['agent','sibling'].map(text=>({
      id:text,type:'function',function:{name:tool.name,arguments:JSON.stringify({text,mode:'denyEffect'})}
    }))
    const message={role:'assistant',content:null,tool_calls}
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({id:'local',object:'chat.completion',model,
      choices:[{index:0,message,finish_reason:'tool_calls'}]}))
  }catch(err){
    providerFailure??=err
    res.writeHead(400).end()
  }
})
const port=9476
const ui=expr=>page.eval(expr)
const role=id=>'[data-role="'+id+'"]'
const query=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const control=id=>'[...document.querySelectorAll('+JSON.stringify(role(id))+')].find(e=>e.getClientRects().length&&!e.disabled)'
const wait=async expr=>{
  const result=await until(expr,()=>providerFailure||ui(expr))
  if(providerFailure)throw providerFailure
  return result
}
async function click(id){
  const target=control(id)
  await wait('!!'+target)
  await ui(target+'.click();true')
}
async function fresh(){
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  assert.ok(app.denyNextReview,'isolated review fixture required')
  page=await app.main.workspace('rmt-macro')
  await wait('!!'+control('home-macro-new'))
}
async function close(){
  const result=await app.close()
  app=undefined
  assert.equal(result.code,0)
}

async function setup(){
  await installWriter(home)
  await fresh()
  tool=await app.main.eval("import('./protocol.js').then(async({request})=>{"+
    "const {stamp}=(await request('plugins.refresh')).plugins.find(p=>p.name==='writer');"+
    "await request('plugins.setEnabled',{name:'writer',stamp,enabled:true});"+
    "return (await request('plugins.refresh')).tools.find(t=>t.plugin==='writer'&&t.rawName==='append')})")
  assert.ok(tool?.definition)
  await promptMacroTools(app.main,'writer','append')
  const binding=await ui("import('./protocol.js').then(({request})=>request('macro.catalog',{}))")
  const {macroDefinition}=binding.find(row=>row.definition===tool.definition)
  assert.ok(macroDefinition)
  await close()
  // Stored steps use the catalog identity, including a qualified server ID.
  const step={kind:'tool',id:'write',plugin:tool.plugin,server:tool.server,rawName:tool.rawName,definition:macroDefinition,
    args:{text:'macro',mode:'denyEffect'},failure:{retries:2,delayMs:10,ignore:true}}
  const item={kind:'macro',parent:null,id:'evidence',name:'核对一次写入',steps:[step,{kind:'return',id:'next',value:42}]}
  // The first launch has already acquired its store. A late change to the
  // old location must never replace the current library on restart.
  await mkdir(path.dirname(legacyLibrary),{recursive:true})
  await writeFile(legacyLibrary,original)
  await mkdir(macroFile(home),{recursive:true})
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[item]}))
}

async function macro(){
  await fresh()
  const catalog=()=>app.main.eval("import('./protocol.js').then(({request})=>request('tools.catalog'))")
  await until('private writer discovered after restart',async()=>
    (await catalog()).tools.some(t=>t.plugin==='writer'&&t.rawName==='append'&&t.definition===tool.definition))
  await wait("import('./protocol.js').then(async({request})=>(await request('macro.catalog',{})).some(t=>t.definition==="+JSON.stringify(tool.definition)+"))")
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  await trustFixtureMacro(ui,'evidence')
  const row=query('[data-macro-id="evidence"]')
  await wait(row+'?.getClientRects().length')
  await ui(row+'.click();true')
  await wait(row+'.ariaCurrent==="true"')
  await ui("import('./protocol.js').then(({runtimeEvents})=>{"+
    "window.observed=[];runtimeEvents.addEventListener('macro.step',({detail})=>observed.push(detail.step.name));"+
    "runtimeEvents.addEventListener('macro.done',({detail})=>{window.finished=detail})})")
  await click('macro-run')
  await wait('window.finished||!!'+control('macro-once'))
  assert.equal(await ui('window.finished??null'),null,'the write must wait for approval')
  await click('macro-once')
  // Manual runs stop at the repair decision. Check the independent row
  // before choosing to end the step, without authorizing a new intent.
  await wait(query(role('macro-repair'))+'?.innerText.includes("重复操作")')
  assert.equal(await rows(),'macro\n')
  await click('repair-fail')
  const result=await wait('window.finished')
  assert.deepEqual(result.outcome,{ignoredFailures:0,unresolvedEffects:1})
  assert.ok(result.error&&!result.returned)
  const events=await ui('observed')
  for(const name of ['retry','ignore','return'])assert.ok(!events.includes(name))
  assert.equal(await rows(),'macro\n')
  console.log('PASS packaged macro: one physical row, no retry, no ignore, no next step')
}

async function agent(){
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  page=await app.main.workspace('rmt-chat')
  await click('settings')
  await wait('!!'+control('base'))
  await setValue(page,role('base'),'http://127.0.0.1:'+server.address().port+'/v1')
  await setValue(page,role('model'),model)
  await click('save-settings')
  await wait('!'+control('save-settings'))
  await click('tool-toggle')
  const target=query('input[data-tool="'+tool.name+'"]')
  await wait(target+'?.getClientRects().length')
  await ui(target+'.click();true')
  await click('tool-done')
  await setValue(page,role('composer'),'只写入一行并核对结果。')
  await click('send')
  await click('allow-once')
  const states='[...document.querySelectorAll('+JSON.stringify(role('tool-call'))+')].map(e=>e.dataset.state)'
  await wait('!'+control('stop')+'&&'+states+'.length===2')
  assert.deepEqual(await ui(states),['error','stopped'])
  assert.ok(await ui('document.body.innerText.includes("待核对")'))
  assert.equal(turns,1)
  assert.equal(await rows(),'macro\nagent\n')
  console.log('PASS packaged agent: one model turn, one row, sibling stopped, no resubmission')
}

async function evidence(){
  const dir=path.join(home,'tool-receipts'),receipts=[]
  const readIndex=async()=>JSON.parse(await readFile(dir+'.index','utf8'))
  const index=await readIndex()
  assert.equal(index.version,1)
  const files=await readdir(dir)
  assert.deepEqual(files.sort(),Object.keys(index.shards).map(key=>key+'.json').sort())
  for(const file of files){
    const bytes=await readFile(path.join(dir,file))
    const {details,archive}=index.shards[path.basename(file,'.json')]
    assert.equal(createHash('sha256').update(bytes).digest('hex'),details)
    assert.equal(archive,null)
    const data=JSON.parse(bytes.toString('utf8'))
    receipts.push(...data.records.map(r=>r.receipt))
  }
  assert.equal(new Set(receipts.map(r=>r.id)).size,2)
  assert.equal(receipts.length,2)
  for(const {attempts} of receipts){
    assert.equal(attempts.length,1)
    assert.equal(attempts[0].state,'failed')
    assert.deepEqual(attempts[0].evidence,{delivery:'responded',reported:'none'})
  }
  await fresh()
  await close()
  assert.equal(await readFile(legacyLibrary,'utf8'),original)
  assert.deepEqual(await readIndex(),index,'restart must not issue or revise an operation')
  if(providerFailure)throw providerFailure
  assert.equal(turns,1)
  assert.equal(await rows(),'macro\nagent\n')
  console.log('PASS two distinct durable receipts preserve false claims, restart does not replay either write')
}
try{
  await setup()
  await macro()
  await agent()
  await close()
  await evidence()
}catch(error){
  if(app){
    console.error(await ui('({result:window.finished,steps:window.observed,text:document.body.innerText.slice(0,260)})').catch(()=>null))
    console.error(await app.main.eval("import('./protocol.js').then(async({request})=>{const c=await request('tools.catalog');const p=c.plugins.find(p=>p.name==='writer');return {enabled:p?.enabled,available:c.tools.filter(t=>t.plugin==='writer').map(t=>t.name),warnings:c.pluginWarnings}})").catch(()=>null))
  }
  throw error
}finally{
  server.closeAllConnections()
  server.close()
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  }
}
