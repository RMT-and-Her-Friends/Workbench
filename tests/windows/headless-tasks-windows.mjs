// 桌面只负责核对授权。临时目录中的归档由无界面命令实际执行。
import assert from 'node:assert/strict'
import {spawn,spawnSync} from 'node:child_process'
import {randomBytes} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {launch,setValue,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
assert.equal(process.env.RMT_TEST_SUITE,'headless-tasks')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-headless-tasks-'))
const executable=process.env.RMT_WORKBENCH_EXE
const env={...process.env,RMT_WORKBENCH_HOME:home}
const output=path.resolve('dist/headless-tasks')
const evidence={windows:os.release(),node:process.version,approvals:[]}
const cases=[
  ['first','下载整理','downloads','archive'],
  ['peer','独立整理','inbox','stored'],
  ['timer','仅按时间整理','scheduled','timer-only']
].map(([id,name,from,to])=>({id,name,from:path.join(home,from),to:path.join(home,to),file:id+'.txt'}))
const [first,peer,timer]=cases
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app,page
const call=(method,params={})=>page.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
async function desktop(){
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await page.wait(el(role('home-macro-new'))+'?.disabled===false')
}
async function close(){
  const {code}=await app.close()
  app=undefined
  assert.equal(code,0)
}
async function click(name){
  const node=el(name.startsWith('[')?name:role(name))
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")',{label:name})
  await page.eval(node+'.click();true')
}
async function approve(item){
  await click('[data-macro-id="'+item.id+'"]')
  await click('macro-triggers')
  await click('trigger-add-interval')
  await setValue(page,role('trigger-seconds'),'3600')
  if(item===first)await setValue(page,role('trigger-macro-limit'),'90')
  await click('trigger-save')
  const summary=el('#macro-automation[open] '+role('automation-summary'))+'.textContent'
  await page.wait(el(role('automation-headless'))+'?.checked===false')
  assert.doesNotMatch(await page.eval(summary),/允许无界面脚本/)
  if(item!==timer){
    await click('automation-headless')
    await page.wait(summary+'.includes("允许无界面脚本")&&!'+el(role('automation-allow'))+'.disabled')
  }
  const text=await page.eval(summary)
  if(item===first)assert.match(text,/最长运行时间\s+90 秒（宏设置）/)
  for(const part of [item.name,item.from,item.to,'每 3600 秒','archive_files'])assert.ok(text.includes(part),text)
  app.expectDraft(text)
  await click('automation-allow')
  await page.wait('!'+el('#macro-triggers[open]'))
  assert.ok(app.reviews.at(-1)?.approved)
  evidence.approvals.push({macroId:item.id,summary:text})
}
function single(...args){
  const result=spawnSync(executable,args,{env,encoding:'utf8',input:'',timeout:12000,windowsHide:true})
  assert.ifError(result.error)
  return result
}
async function setup(){
  await desktop()
  const occupied=single('--headless','host.status','--json')
  assert.equal(occupied.status,1)
  assert.match(occupied.stderr,/已有宿主正在使用此账户/)
  evidence.cliRejected=occupied.stderr.trim()
  const catalog=await call('tools.catalog')
  const {plugin,server,rawName,definition}=catalog.tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='archive_files')
  const {macroDefinition}=(await call('macro.catalog')).find(t=>t.definition===definition)
  assert.ok(macroDefinition)
  const {version,stamp}=catalog.plugins.find(p=>p.name===plugin)
  evidence.tool={plugin,server,rawName,version,stamp,definition,macroDefinition}
  const {library,revision}=await call('macro.open')
  for(const {id,name,from,to,file} of cases){
    await mkdir(from)
    await mkdir(to)
    await writeFile(path.join(from,file),name,{flag:'wx'})
    library.items.push({kind:'macro',id,name,steps:[
      {kind:'tool',id:'move'+id,plugin,server,rawName,definition:macroDefinition,args:{path:from,destination:to}},
      // 在归档后保持可停止状态，不消耗 CPU 或调用其他工具。
      {kind:'variable',id:'hold'+id,scope:'shared',op:'wait',name:'放行',value:true,timeoutMs:120000}
    ]})
  }
  await call('macro.put',{library,revision,created:cases.map(t=>t.id),referenceVersion:2,operationId:crypto.randomUUID()})
  await close()
  await desktop()
  if(await page.eval('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  for(const item of cases)await approve(item)
  const {triggers}=await call('macro.open')
  for(const item of cases){
    const grant=triggers.automations[item.id]
    assert.ok(grant.grantId&&!grant.blocked)
    item.start={macroId:item.id,grantId:grant.grantId,operationId:randomBytes(16).toString('hex')}
    assert.deepEqual(await readdir(item.to),[])
  }
  await close()
}

async function session(check){
  const child=spawn(executable,['--headless'],{env,windowsHide:true,timeout:70000,stdio:['pipe','pipe','inherit']})
  const done=once(child,'exit')
  const stream=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  let serial=0
  async function ask(method,params){
    const id=++serial
    child.stdin.write(JSON.stringify({id,method,params})+'\n')
    const line=await stream.next()
    assert.equal(line.done,false,method)
    const reply=JSON.parse(line.value)
    assert.equal(reply.id,id)
    assert.ok(!reply.error,method+' '+reply.error)
    return reply.result
  }
  try{
    assert.equal((await ask('host.start')).running,true)
    const commands=await until('发现无界面宏任务命令',async()=>{
      const list=(await ask('commands.list')).find(c=>c.method==='commands.invoke').commands
      const targets=Object.fromEntries(list.filter(c=>c.target.service==='macro'&&c.target.plugin==='rmt-macro-service')
        .map(c=>[c.target.operation,c.target]))
      return targets.headlessTasks&&targets.headlessStart&&targets.headlessStatus&&targets
    })
    const invoke=(operation,params)=>ask('commands.invoke',{target:commands[operation],params})
    const start=item=>invoke('headlessStart',item.start)
    const status=item=>invoke('headlessStatus',{operationId:item.start.operationId})
    const {plans}=await invoke('headlessTasks',{})
    assert.deepEqual(plans.map(p=>p.macroId).sort(),['first','peer'])
    for(const {macroId,grantId} of plans)assert.equal(cases.find(t=>t.id===macroId).start.grantId,grantId)
    await check({ask,start,status,commands,plans})
    assert.ok((await ask('host.exit')).exiting)
  }finally{
    child.stdin.end()
    const [code]=await done
    assert.equal(code,0)
  }
}
const identity=({source,taskId})=>({source,taskId})
async function launchTasks({ask,start,status,commands,plans}){
  evidence.commands=commands
  evidence.plans=plans
  const occupied=single()
  assert.equal(occupied.status,1)
  assert.match(occupied.stderr,/already running|已有宿主/)
  evidence.desktopRejected=occupied.stderr.trim()
  evidence.blocked=await start(timer)
  assert.equal(evidence.blocked.state,'blocked')
  assert.match(evidence.blocked.reason,/无界面.*授权/)
  assert.deepEqual(await status(timer),evidence.blocked)
  for(const item of [first,peer]){
    const admitted=await start(item)
    assert.equal(admitted.state,'admitted',JSON.stringify(admitted))
    assert.equal(admitted.operationId,item.start.operationId)
    assert.equal(admitted.source,'macro')
    assert.ok(admitted.taskId&&admitted.runId)
    await until(item.name,async()=>await readFile(path.join(item.to,item.file),'utf8')===item.name)
    const receipt=await until('核对归档尝试',async()=>{
      const result=await status(item)
      return result.writes.length&&result
    })
    assert.equal(receipt.taskId,admitted.taskId)
    assert.equal(receipt.writes.length,1)
    const [write]=receipt.writes
    assert.ok(write.operationId&&write.evidence)
    assert.equal(write.attempt,1)
    assert.equal(write.effect,'unknown')
    const running=await ask('tasks.result',identity(admitted))
    assert.equal(running.exitCode,2)
    assert.equal(running.terminal,false)
    evidence[item.id]={admitted,receipt,running}
  }
  const a=identity(evidence.first.admitted),b=identity(evidence.peer.admitted)
  assert.notEqual(a.taskId,b.taskId)
  const control=await ask('tasks.control',{source:a.source,id:a.taskId,action:'stop'})
  assert.equal(control.dispatched,true)
  await until('等待原任务停止',async()=>(await ask('tasks.lookup',a)).state==='stopped')
  evidence.stopped=await ask('tasks.result',a)
  assert.equal(evidence.stopped.exitCode,4)
  evidence.unaffected=await ask('tasks.lookup',b)
  assert.equal(evidence.unaffected.taskId,b.taskId)
  assert.equal(evidence.unaffected.terminal,false)
  assert.equal(evidence.unaffected.state,'running')
}
function processResult(task){
  const result=single('--headless','tasks.result',JSON.stringify(identity(task)),'--json')
  const {result:row}=JSON.parse(result.stdout)
  assert.equal(row.taskId,task.taskId)
  assert.equal(result.status,row.exitCode)
  assert.equal(row.terminal,true)
  return row
}
async function afterExit({ask,start,status}){
  assert.deepEqual(await status(timer),evidence.blocked)
  for(const item of [first,peer]){
    const original=evidence[item.id]
    const lookup=await ask('tasks.result',identity(original.admitted))
    assert.equal(lookup.exitCode,original.afterExit.exitCode)
    const receipt=await status(item)
    assert.equal(receipt.taskId,original.admitted.taskId)
    assert.equal(receipt.runId,original.admitted.runId)
    const attempts=row=>row.writes.map(({operationId,attempt,effect})=>({operationId,attempt,effect}))
    assert.deepEqual(attempts(receipt),attempts(original.receipt))
    assert.ok(receipt.writes[0].evidence)
    // 新增文件应留在原地。即便脚本重传同一启动请求，也只能取得原回执。
    await writeFile(path.join(item.from,'new.txt'),'留在原地',{flag:'wx'})
    assert.deepEqual(await start(item),original.admitted)
    assert.deepEqual(await status(item),receipt)
    original.afterRestart=receipt
  }
  assert.deepEqual((await ask('tasks.snapshot')).active.filter(row=>row.source==='macro'),[])
}

try{
  await setup()
  await session(launchTasks)
  evidence.first.afterExit=processResult(evidence.first.admitted)
  evidence.peer.afterExit=processResult(evidence.peer.admitted)
  assert.equal(evidence.first.afterExit.exitCode,4)
  assert.ok([3,4].includes(evidence.peer.afterExit.exitCode))
  await session(afterExit)
  for(const item of [first,peer]){
    assert.deepEqual(await readdir(item.to),[item.file])
    assert.equal(await readFile(path.join(item.to,item.file),'utf8'),item.name)
    assert.deepEqual(await readdir(item.from),['new.txt'])
    evidence[item.id].files={source:await readdir(item.from),target:await readdir(item.to)}
  }
  assert.deepEqual(await readdir(timer.to),[])
  assert.deepEqual(await readdir(timer.from),[timer.file])
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：桌面与无界面互斥，仅定时授权被拒绝，两个归档独立停止和退出，按原任务和写入记录核对，重复提交未重发')
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await page?.eval('document.body.innerText.slice(-1200)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-headless-tasks-'))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
