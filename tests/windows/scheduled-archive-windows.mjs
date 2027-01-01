// 隔离桌面和临时资料，真实执行服务端定时器与 rmt-files 工具。
import assert from 'node:assert/strict'
import {createServer} from 'node:net'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {macroFile} from '../helpers/plugin-data.mjs'
import {launch,setValue,sleep} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
assert.equal(process.env.RMT_TEST_SUITE,'scheduled-archive')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-scheduled-archive-'))
const source=path.join(home,'downloads'),target=path.join(home,'archive')
const output=path.resolve('dist/scheduled-archive')
const evidence={windows:os.release(),node:process.version,batches:[]}
const role=id=>'[data-role="'+id+'"]'
const q=s=>'document.querySelector('+JSON.stringify(s)+')'
const dialog='#macro-triggers[open]',review='#macro-automation[open]'
let app,page
const call=(method,params={})=>page.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
const read=name=>readFile(macroFile(home,name+'.json'),'utf8')
const saved=async()=>JSON.parse(await read('library')).items.find(m=>m.id==='parent')
const tool=async()=>(await call('tools.catalog')).tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='archive_files')
async function open(){
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await page.wait(q(role('home-macro-new'))+'?.disabled===false')
}
async function click(id){
  const node=q(id.startsWith('[')?id:role(id))
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await page.eval(node+'.click();true')
}
async function preview(add){
  await click('macro-triggers')
  if(add){
    await click('trigger-add-interval')
    await setValue(page,role('trigger-seconds'),'2')
  }else await click('trigger-enabled')
  await click('trigger-save')
  await page.wait(q(review+' '+role('automation-summary'))+'?.textContent')
  const text=await page.eval(q(role('automation-summary'))+'.textContent')
  for(const part of ['下载定时整理','归档子任务','rmt-files','archive_files',source,target,'外发接收方　无'])assert.ok(text.includes(part),text)
  assert.match(text,/每\s*2\s*秒/)
  return text
}
async function exitReview(){
  await page.wait('!'+q(review))
  await click('trigger-cancel')
  await page.wait('!'+q(dialog))
}
async function batch(index,names){
  await page.wait('trace.done.length>='+index)
  const result=await page.eval('trace.done['+(index-1)+']')
  assert.ok(!result.error&&!result.cancelled&&!result.timedOut,JSON.stringify(result))
  assert.ok(await page.eval('trace.started.some(s=>s.macroId==="parent"&&s.id==='+JSON.stringify(result.id)+')'))
  assert.ok(await page.eval('trace.step.some(s=>s.id==='+JSON.stringify(result.id)+'&&s.step.name==="archive_files"&&s.step.state==="success")'))
  assert.deepEqual(await readdir(source),[])
  for(const name of names)assert.equal(await readFile(path.join(target,name),'utf8'),name)
  evidence.batches.push({names,result})
}
try{
  await mkdir(source)
  await mkdir(target)
  const first=['甲.txt','乙.txt'],second=['丙.txt','丁.txt']
  const samples=names=>Promise.all(names.map(name=>writeFile(path.join(source,name),name,{flag:'wx'})))
  await samples(first)
  await open()
  const {plugin,server,rawName,definition,policies}=await tool()
  const binding=(await call('macro.catalog')).find(t=>t.definition===definition)
  assert.ok(binding?.macroDefinition)
  const {version,stamp}=(await call('tools.catalog')).plugins.find(p=>p.name===plugin)
  evidence.tool={plugin,server,rawName,version,stamp,definition,macroDefinition:binding.macroDefinition}
  const {library,revision}=await call('macro.open')
  const step={id:'move',kind:'tool',plugin,server,rawName,definition:binding.macroDefinition,args:{path:source,destination:target}}
  library.items.push({kind:'macro',id:'child',name:'归档子任务',steps:[step]},
    {kind:'macro',id:'parent',name:'下载定时整理',steps:[{kind:'call',id:'invoke',macroId:'child',args:{}}]})
  await call('macro.put',{library,revision,created:['child','parent'],referenceVersion:2,operationId:crypto.randomUUID()})
  await app.close()
  app=null
  await open()
  if(await page.eval('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  await click('[data-macro-id="parent"]')
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.trace={started:[],step:[],done:[]}
    for(const key of Object.keys(trace))runtimeEvents.addEventListener('macro.'+key,({detail})=>trace[key].push(detail))
  })`)
  const initial=await read('library'),before=app.reviews.length
  await preview(true)
  await click('automation-cancel')
  await exitReview()
  assert.equal(await read('library'),initial)
  await preview(true)
  await click('automation-manual')
  await page.wait('!'+q(dialog))
  evidence.manual=(await saved()).triggers
  assert.equal(evidence.manual.length,1)
  assert.equal(evidence.manual[0].enabled,false)
  await sleep(2300)
  assert.equal(await page.eval('trace.started.length'),0)
  assert.deepEqual(await readdir(target),[])
  assert.equal(app.reviews.length,before)

  const manual=await read('library'),access=await read('access')
  app.denyNextReview('prepared')
  app.expectDraft(await preview(false))
  await click('automation-allow')
  await exitReview()
  assert.equal(await read('library'),manual)
  assert.equal(await read('access'),access)
  assert.ok(app.reviews.at(-1)?.matched&&!app.reviews.at(-1).approved)
  evidence.summary=await preview(false)
  app.expectDraft(evidence.summary)
  await click('automation-allow')
  await page.wait('!'+q(dialog))
  evidence.automatic=(await saved()).triggers
  assert.equal(evidence.automatic[0].enabled,true)
  await batch(1,first)
  await samples(second)
  await batch(2,second)
  // 同名冲突须保留原文件，且不退回到逐文件询问。
  const duplicate=first[0]
  await writeFile(path.join(source,duplicate),'保留新文件',{flag:'wx'})
  await page.wait('trace.done.length>=3')
  assert.equal(await readFile(path.join(source,duplicate),'utf8'),'保留新文件')
  assert.equal(await readFile(path.join(target,duplicate),'utf8'),duplicate)
  evidence.conflict=await page.eval('trace.done[2]')
  assert.ok(evidence.conflict.error)
  assert.equal(await page.eval('trace.step.some(e=>e.ticket)'),false)
  evidence.reviews=app.reviews.slice(before)
  assert.deepEqual(evidence.reviews.map(r=>[r.kind,r.approved]),[['prepared',false],['prepared',true]])
  assert.deepEqual((await tool()).policies,policies)

  const changed=path.join(home,'other')
  await mkdir(changed)
  const live=await call('macro.open')
  live.library.items.find(m=>m.id==='child').steps[0].args.destination=changed
  const result=await call('macro.put',{library:live.library,revision:live.revision,referenceVersion:2,operationId:crypto.randomUUID()})
  evidence.blocked=result.triggers.errors[evidence.automatic[0].id]
  assert.match(evidence.blocked,/重新核对自动化范围/)
  await sleep(2300)
  assert.equal(await page.eval('trace.started.length'),3)
  assert.deepEqual(await readdir(changed),[])
  assert.equal(await readFile(path.join(source,duplicate),'utf8'),'保留新文件')
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：取消和仅手动不启动，原生拒绝保留原选择，两批文件定时归档，重名不覆盖，目标变更后阻断')
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await page?.eval('document.body.innerText.slice(-1100)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-scheduled-archive-'))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
