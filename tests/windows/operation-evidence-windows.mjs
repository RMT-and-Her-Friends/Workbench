// 通过宏核对实际写入行数和持久化执行回执。
import {fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {installWriter} from '../fixtures/writer-package.mjs'
import {getTargets,installAgent,launch,promptMacroTools,setValue,trustFixtureMacro,until} from '../helpers/windows.mjs'

const output=path.resolve('dist/operation-evidence')
const rows=(file='rows')=>readFile(path.join(fixtureData(home,'writer'),file),'utf8')
let home,app,page,tool
const port=9476
const ui=expr=>page.eval(expr)
const role=id=>'[data-role="'+id+'"]'
const query=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const control=id=>'[...document.querySelectorAll('+JSON.stringify(role(id))+')].find(e=>e.getClientRects().length&&!e.disabled)'
const wait=async expr=>{
  const result=await until(expr,()=>ui(expr))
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

async function setup(jsonl,withAgent){
  await installWriter(home,{},{jsonl})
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
  if(withAgent)await installAgent(app.main)
  await close()
  // Stored steps use the catalog identity, including a qualified server ID.
  const step={kind:'tool',id:'write',plugin:tool.plugin,server:tool.server,rawName:tool.rawName,definition:macroDefinition,
    args:jsonl?{text:'original line'}:{text:'macro',mode:'denyEffect'},failure:{retries:2,delayMs:10,ignore:true}}
  const item={kind:'macro',parent:null,id:'evidence',name:'核对一次写入',steps:[step,{kind:'return',id:'next',value:42}]}
  await mkdir(macroFile(home),{recursive:true})
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[item]}))
}

async function openMacro(){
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
    "runtimeEvents.addEventListener('macro.step',({detail})=>observed.push(detail.step.name));"+
    "runtimeEvents.addEventListener('macro.done',({detail})=>{window.finished=detail})})")
}

async function run(effect,previous){
  await ui('window.finished=null;window.observed=[]')
  await click('macro-run')
  await wait('window.finished||!!'+control('macro-once'))
  assert.equal(await ui('window.finished??null'),null,'the write must wait for approval')
  await click(effect==='notSent'?'macro-deny':'macro-once')
  await wait('window.finished||!!'+control('repair-fail'))
  if(effect!=='unknown'){
    assert.equal(await ui('!!'+control('repair-fail')),false,'拒绝和写入断线不能进入重试')
  }else{
    assert.match(await ui(query(role('macro-repair'))+'.innerText'),/重复操作/)
    assert.equal(await rows(),'macro\n')
    await click('repair-fail')
  }
  const result=await wait('window.finished')
  if(effect==='unknown')assert.deepEqual(result.outcome,{ignoredFailures:0,unresolvedEffects:1})
  assert.ok(result.error&&!result.returned)
  const events=await ui('observed')
  for(const name of ['retry','ignore','return'])assert.ok(!events.includes(name))
  assert.ok(result.id)
  const runId=result.id,taskId=await history(previous)
  const row=await operation(runId,effect)
  return {runId,taskId,row,initial:await details(row)}
}

async function operation(runId,effect){
  const {rows}=await ui("import('./protocol.js').then(({request})=>request('macro.operationEvidence',"+JSON.stringify({runId})+"))")
  assert.equal(rows.length,1)
  const [row]=rows
  assert.equal(row.effect,effect)
  assert.equal(row.ownerId,'evidence')
  assert.equal(row.nodeId,'write')
  assert.equal(row.attempt,effect==='notSent'?0:1)
  if(effect==='notSent')assert.equal(row.operationId,'')
  else assert.ok(row.operationId)
  for(const key of ['plugin','server','rawName'])assert.equal(row[key],tool[key])
  for(const key of ['sourceStamp','definition','argumentsDigest','parameters','evidence'])assert.ok(row[key],key)
  return row
}

async function history(previous){
  const exclude=previous?':not([data-task-id="'+previous+'"])':''
  const button=query(role('macro-tasks')),action=query('.task-history [data-task-id]'+exclude+' '+role('task-operation'))
  await app.main.wait(button+'?.getClientRects().length')
  await app.main.eval(button+'.click();true')
  await app.main.wait(action+'?.getClientRects().length')
  const task=await app.main.eval('({...'+action+'.closest("[data-task-id]").dataset})')
  assert.equal(task.state,'error')
  await app.main.eval(action+'.click();true')
  return task.taskId
}

async function details(row){
  const item=query(role('operation-evidence')+' '+role('operation-item'))
  await wait(item+'?.getClientRects().length')
  const rendered=await ui(`(()=>{
    const item=${item}
    const read=id=>item.querySelector('[data-role=operation-'+id+']').textContent
    return {...item.dataset,effectLabel:read('effect'),source:read('source'),location:read('location'),
      parameters:read('parameters'),target:read('target'),current:read('current'),action:read('action')}
  })()`)
  for(const key of ['operationId','nodeId','ownerId','effect'])assert.equal(rendered[key],row[key])
  const labels={notSent:'未发出',applied:'已生效',partial:'部分生效',unknown:'结果未知'}
  assert.equal(rendered.effectLabel,labels[row.effect])
  assert.match(rendered.location,/核对一次写入.*第 1 步/)
  assert.match(rendered.action,row.effect==='notSent'?/核对权限/:/重复执行/)
  assert.ok(rendered.source.includes(row.evidence))
  for(const key of ['parameters','target'])assert.ok(rendered[key].includes(row[key]),key)
  assert.ok(rendered.current.includes(row.current.split('，')[0]),rendered.current)
  return rendered
}

async function editAndRevoke(original){
  await click('operation-locate')
  const field='.mc-steps [data-node-id=write] [data-param=text]'
  await wait(query(field)+'?.getClientRects().length')
  assert.equal(await ui(query(field)+'.value'),original)
  await setValue(page,field,'edited line')
  await ui(query(role('macro-save'))+'.click();true')
  await until('已保存修改后的参数',async()=>{
    const library=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
    return library.items.find(m=>m.id==='evidence').steps[0].args.text==='edited line'
  })
  const denied=await app.main.eval(`import('./protocol.js').then(async({request})=>{
    const catalog=await request('plugins.refresh')
    const {stamp}=catalog.plugins.find(p=>p.name==='writer')
    const tool=catalog.tools.find(t=>t.plugin==='writer'&&t.rawName==='append')
    const receipt=await request('tools.policy',{plugin:'writer',stamp,source:'global',mode:'deny',
      tool:tool.policyKey,definition:tool.definition})
    const {publishCatalog}=await import('./plugin-runtime.js')
    publishCatalog(receipt)
    return receipt.tools.find(t=>t.definition===tool.definition).policies
  })`)
  assert.ok(Object.keys(denied).length&&Object.values(denied).every(p=>p.blocked))
}

async function checkOriginal(runId,original){
  const row=await operation(runId,original.effect)
  for(const key of ['operationId','sourceStamp','definition','argumentsDigest','parameters','target'])
    assert.equal(row[key],original[key],key)
  assert.match(row.current,/参数设置已修改/)
  return row
}

async function diagnoseBlocked({runId,taskId,row},withAgent){
  const digest=async file=>createHash('sha256').update(await readFile(file)).digest('hex')
  const permissions=async()=>({
    tools:await digest(path.join(home,'plugins.permissions.json')),
    macros:await digest(macroFile(home,'access.json')),
    library:await digest(macroFile(home,'library.json'))
  })
  await wait("import('./protocol.js').then(async({request})=>(await request('macro.catalog',{})).some(t=>t.definition==="+JSON.stringify(tool.definition)+"))")
  const before=await permissions()
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.starts=0
    runtimeEvents.addEventListener('macro.hotkey',()=>starts++)
  })`)
  await click('macro-menu')
  await click('macro-dependencies')
  const blocked=query(role('run-dependencies')+' [data-state="blocked"]')
  await wait(blocked+'?.getClientRects().length')
  const problem=await ui(blocked+'.innerText')
  for(const part of ['第 1 步','writer','append','工具已禁用'])assert.ok(problem.includes(part),problem)
  const advice={}
  async function explain(source,expected){
    await click(source+'-explain')
    const text=await until(source+' 处理建议',async()=>{
      const value=await ui(query(role(source+'-advice'))+'?.innerText')
      return expected.test(value)&&value
    })
    advice[source]=text
  }
  if(withAgent)await explain('dependency',/工具已禁用.*核对/)
  await click('dependency-history')
  const current=await checkOriginal(runId,row)
  const result=await details(current)
  assert.equal(await ui(query(role('operation-run-id'))+'.value'),runId)
  const {ownerId,nodeId,plugin,server,rawName}=row
  const step={ownerId,nodeId,plugin,server,rawName}
  const lookup=p=>ui("import('./protocol.js').then(({request})=>request('macro.stepOperations',"+JSON.stringify(p)+"))")
  assert.deepEqual((await lookup(step)).runs,[{runId,taskId}])
  assert.deepEqual((await lookup({...step,nodeId:'next'})).runs,[])
  if(withAgent)await explain('operation',/结果未知.*核对.*重复执行/)
  await click('operation-locate')
  const field=query('.mc-steps [data-node-id=write] [data-param=text]')
  await wait(field+'?.getClientRects().length')
  assert.equal(await ui(field+'.value'),'edited line')
  const after=await permissions()
  assert.deepEqual(after,before,'核对原操作不能修改宏或授权')
  const starts=await ui('window.starts')
  assert.equal(starts,0)
  return {problem,advice,result,before,after,starts}
}

async function evidence(jsonl,operationId){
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
  assert.equal(new Set(receipts.map(r=>r.id)).size,1)
  assert.equal(receipts.length,1)
  assert.equal(receipts[0].id,operationId)
  for(const {attempts} of receipts){
    assert.equal(attempts.length,1)
    assert.equal(attempts[0].state,'failed')
    if(jsonl)assert.equal(attempts[0].evidence.delivery,'unconfirmed')
    else assert.deepEqual(attempts[0].evidence,{delivery:'responded',reported:'none'})
  }
  return {index,delivery:receipts[0].attempts[0].evidence.delivery}
}

function checkAppend(contents,id,missing=0){
  const line=nonce=>JSON.stringify({id,number:1,nonce,text:'original line'})+'\n'
  const {nonce}=JSON.parse(contents+(missing?line('').slice(-missing):''))
  assert.ok(typeof nonce==='string'&&nonce)
  const expected=line(nonce)
  assert.equal(contents,expected.slice(0,expected.length-missing))
  return nonce
}

async function deniedAndPartial(){
  const notSent=await run('notSent')
  assert.match(notSent.row.evidence,/发出前/)
  await assert.rejects(rows('records.jsonl'),{code:'ENOENT'})
  await click('operation-locate')
  const partial=await run('partial',notSent.taskId)
  assert.notEqual(partial.runId,notSent.runId)
  assert.match(partial.row.evidence,/宿主.*部分/)
  await close()
  const {delivery}=await evidence(true,partial.row.operationId)
  // 只有本次尝试的前缀，完整的操作标识后恰好缺失末尾 5 字节。
  checkAppend(await rows('records.jsonl'),partial.row.operationId,5)
  return {notSent:{...notSent,attempts:0},partial:{...partial,delivery,attempts:1,missingBytes:5}}
}

async function scenario(jsonl,withAgent=false){
  home=await mkdtemp(path.join(os.tmpdir(),'rmt-operation-evidence-'))
  try{
    await setup(jsonl,withAgent)
    await openMacro()
    if(jsonl==='partial')return await deniedAndPartial()
    const report=await run(jsonl?'applied':'unknown')
    const {runId,taskId,row}=report
    const file=jsonl?'records.jsonl':'rows',original=await rows(file)
    if(jsonl){
      const nonce=checkAppend(original,row.operationId)
      assert.match(row.evidence,/宿主/)
      assert.match(row.target,/records\.jsonl/)
      assert.match(row.current,/参数设置未变化/)
      assert.match(row.parameters,/text.*13 字符/)
      assert.ok(!row.parameters.includes('original line'))
      assert.ok(!JSON.stringify(row).includes(nonce))
      await editAndRevoke('original line')
      assert.equal(await history(),taskId)
      const changed=await checkOriginal(runId,row)
      await details(changed)
      await click('operation-refresh')
      report.afterRevocation=await details(changed)
      assert.equal(await rows(file),original)
    }else{
      assert.equal(original,'macro\n')
      assert.match(row.evidence,/提供方自报未生效/)
      await editAndRevoke('macro')
    }
    await close()
    const {index,delivery}=await evidence(jsonl,row.operationId)
    await fresh()
    if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
    if(jsonl){
      await click('operation-recent')
      const latest=await checkOriginal(runId,row)
      report.afterRestart=await details(latest)
      assert.equal(await ui(query(role('operation-run-id'))+'.value'),runId)
    }else report.afterRestart=await diagnoseBlocked(report,withAgent)
    await close()
    assert.deepEqual((await evidence(jsonl,row.operationId)).index,index,'重启后不得新增或修改操作回执')
    assert.equal(await rows(file),original)
    return {...report,delivery,lines:1,attempts:1,sha256:createHash('sha256').update(original).digest('hex')}
  }catch(error){
    if(app){
      console.error(await ui('({result:window.finished,steps:window.observed,text:document.body.innerText.slice(0,260)})').catch(()=>null))
      console.error(await app.main.eval("import('./protocol.js').then(async({request})=>{const c=await request('tools.catalog');const p=c.plugins.find(p=>p.name==='writer');return {enabled:p?.enabled,available:c.tools.filter(t=>t.plugin==='writer').map(t=>t.name),warnings:c.pluginWarnings}})").catch(()=>null))
    }
    throw error
  }finally{
    try{await app?.close()}finally{
      assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
      await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
    }
  }
}

// The default suite also verifies that looking up the original run works
// without the optional Agent package. The Agent suite uses a new profile.
export const diagnoseWrite=()=>scenario(false,true)

if(import.meta.url===pathToFileURL(process.argv[1]).href){
  const denyEffect=await scenario(false),disconnect=await scenario(true),{notSent,partial}=await scenario('partial')
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify({windows:os.release(),node:process.version,denyEffect,disconnect,notSent,partial},null,2)+'\n')
  console.log('通过：未发出、已生效、部分生效、结果未知均可从任务历史核对，改参、撤权和重启后仍只有一次写入')
}
