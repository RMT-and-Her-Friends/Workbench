// 隔离桌面和临时资料，真实执行服务端定时器与 rmt-files 工具。
import assert from 'node:assert/strict'
import {createServer} from 'node:net'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {macroFile} from '../helpers/plugin-data.mjs'
import {launch,setValue,sleep,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
assert.equal(process.env.RMT_TEST_SUITE,'scheduled-archive')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-scheduled-archive-'))
const source=path.join(home,'downloads'),target=path.join(home,'archive')
const changed=path.join(home,'other'),inbox=path.join(home,'inbox'),stored=path.join(home,'stored')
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
  const node=q(id.startsWith('[')||id.startsWith('#')?id:role(id))
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await page.eval(node+'.click();true')
}
async function restart(){
  await app.close()
  app=null
  await open()
  if(await page.eval('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.trace={started:[],step:[],done:[],triggerError:[]}
    for(const key of Object.keys(trace))runtimeEvents.addEventListener('macro.'+key,({detail})=>{
      trace[key].push({...detail,observed:performance.now()})
    })
  })`)
}
async function summary(expected){
  await click('trigger-save')
  await page.wait(q(review+' '+role('automation-summary'))+'?.textContent')
  const text=await page.eval(q(role('automation-summary'))+'.textContent')
  for(const part of [...expected,'rmt-files','archive_files','外发接收方　无'])assert.ok(text.includes(part),text)
  assert.match(text,/每\s*2\s*秒/)
  return text
}
async function preview(add,expected=['下载定时整理','归档子任务',source,target]){
  await click('macro-triggers')
  if(add){
    await click('trigger-add-interval')
    await setValue(page,role('trigger-seconds'),'2')
  }else await click('trigger-enabled')
  return summary(expected)
}
async function approve(text){
  app.expectDraft(text)
  await click('automation-allow')
  await page.wait('!'+q(dialog))
  assert.ok(app.reviews.at(-1)?.approved)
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
async function notice(state){
  const list='#macro-pop[open] '+role('automation-list')
  if(!await page.eval('!!'+q(list)))await click('automation-notices')
  const item=list+' '+role('automation-item')+'[data-macro-id="parent"][data-state="'+state+'"]'
  await page.wait(q(item)+'?.getClientRects().length')
  return item
}
async function recheck(state){
  await click(await notice(state)+' '+role('automation-recheck'))
  await page.wait(q(dialog)+'?.dataset.triggerOwner==="parent"')
  await approve(await summary(['下载定时整理','归档子任务',source,changed]))
}
async function moved(directory,name,contents){
  await until('归档 '+name,async()=>await readFile(path.join(directory,name),'utf8')===contents)
}
async function blockedAndRevoked(step,duplicate){
  for(const dir of [changed,inbox,stored])await mkdir(dir)
  const {library,revision}=await call('macro.open')
  library.items.find(m=>m.id==='child').steps[0].args.destination=changed
  library.items.push({kind:'macro',id:'peer',name:'独立整理',
    steps:[{...step,id:'peerMove',args:{path:inbox,destination:stored}}]})
  const result=await call('macro.put',{library,revision,created:['peer'],referenceVersion:2,operationId:crypto.randomUUID()})
  evidence.blocked=result.triggers.errors[evidence.automatic[0].id]
  assert.match(evidence.blocked,/重新核对自动化范围/)
  await page.wait('trace.triggerError.some(e=>e.macroId==="parent")')
  await sleep(2300)
  assert.equal(await page.eval('trace.started.length'),3)
  evidence.notifications=await page.eval('trace.triggerError.filter(e=>e.macroId==="parent")')
  assert.equal(evidence.notifications.length,1)
  assert.match(evidence.notifications[0].error,/自动归档受阻/)
  assert.ok(!evidence.notifications[0].error.includes(home))
  assert.deepEqual(await readdir(changed),[])
  assert.equal(await readFile(path.join(source,duplicate),'utf8'),'保留新文件')

  // 重新连接后既可直接查询授权状态，也可从通知定位受阻的子宏步骤。
  await restart()
  const blocked=(await call('macro.open')).triggers.automations.parent
  assert.ok(blocked.blocked&&!blocked.revoked&&blocked.grantId)
  assert.equal(blocked.ownerId,'child')
  assert.equal(blocked.nodeId,'move')
  assert.ok(blocked.original.join('\n').includes(target)&&blocked.change.includes(changed)&&blocked.action)
  const item=await notice('blocked')
  evidence.notice=await page.eval(q(item)+'.innerText')
  for(const text of [target,changed,'归档子任务','第 1 步',blocked.action])assert.ok(evidence.notice.includes(text),evidence.notice)
  await click(item+' '+role('automation-locate'))
  await page.wait(q('[data-node-id="move"] [data-param="destination"]')+'?.value==='+JSON.stringify(changed))
  assert.deepEqual(await readdir(changed),[])
  await click('[data-macro-id="peer"]')
  await approve(await preview(true,['独立整理',inbox,stored]))
  await writeFile(path.join(inbox,'a.txt'),'独立任务甲')
  await moved(stored,'a.txt','独立任务甲')
  assert.equal(await page.eval('trace.started.some(s=>s.macroId==="parent")'),false)
  await recheck('blocked')
  await moved(changed,duplicate,'保留新文件')
  const current=(await call('macro.open')).triggers.automations
  assert.ok(current.parent.grantId&&current.peer.grantId&&!current.parent.blocked)
  assert.notEqual(current.parent.grantId,blocked.grantId)
  await click(await notice('ready')+' '+role('automation-revoke'))
  await click('automation-revoke-confirm')
  await page.wait('!'+q('#action[open]')+'&&'+q(role('macro-triggers'))+'?.dataset.triggerState==="error"')
  await click(await notice('revoked')+' '+role('automation-open'))
  const revoked=(await call('macro.open')).triggers.automations
  assert.ok(revoked.parent.revoked&&revoked.parent.blocked)
  assert.equal(revoked.peer.grantId,current.peer.grantId)
  evidence.revoked=revoked.parent
  const parentRuns='trace.started.filter(s=>s.macroId==="parent")'
  const count=await page.eval(parentRuns+'.length')
  await writeFile(path.join(source,'paused.txt'),'等待恢复')
  await writeFile(path.join(inbox,'b.txt'),'独立任务乙')
  await moved(stored,'b.txt','独立任务乙')
  await sleep(2300)
  assert.equal(await page.eval(parentRuns+'.length'),count)
  assert.equal(await readFile(path.join(source,'paused.txt'),'utf8'),'等待恢复')
  assert.deepEqual(await readdir(inbox),[])

  // 恢复指定授权不能解除用户暂停。手动恢复后等下一个周期，不能立即补跑。
  await click('macro-pause')
  await page.wait(q(role('macro-resume'))+'?.getClientRects().length')
  await recheck('revoked')
  const restored=(await call('macro.open')).triggers
  assert.ok(restored.paused&&!restored.automations.parent.blocked)
  assert.notEqual(restored.automations.parent.grantId,current.parent.grantId)
  await sleep(2300)
  assert.equal(await page.eval(parentRuns+'.length'),count)
  assert.equal(await readFile(path.join(source,'paused.txt'),'utf8'),'等待恢复')
  const resumed=await page.eval('performance.now()')
  await click('macro-resume')
  await moved(changed,'paused.txt','等待恢复')
  evidence.resumeDelayMs=await page.eval(parentRuns+'['+count+'].observed')-resumed
  assert.ok(evidence.resumeDelayMs>=1900,evidence.resumeDelayMs)
  evidence.independent=await readdir(stored)
  assert.deepEqual(evidence.independent.sort(),['a.txt','b.txt'])
  assert.deepEqual(app.reviews.filter(r=>r.kind==='prepared').map(r=>r.approved),[true,true,true])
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
  await restart()
  await click('[data-macro-id="parent"]')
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
  await approve(evidence.summary)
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

  await blockedAndRevoked(step,duplicate)
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：两批定时归档、重名不覆盖、变更后通知与定位、单项撤销、独立任务和暂停恢复')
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
