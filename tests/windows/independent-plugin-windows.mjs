// A real ZIP, the public Node SDK and the shipping package manager. The
// distribution directory has no business workspaces, providers or MCP servers.
import assert from 'node:assert/strict'
import {taskDemoArchives,original,updated} from '../helpers/task-demo-archive.mjs'
import {createHash} from 'node:crypto'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,readdir,readFile,rename,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {setTimeout as sleep} from 'node:timers/promises'
import {getTargets,launch,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_DISTRIBUTION,'1')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-independent-'))
const home=path.join(base,'home'),dist=path.join(base,'app')
const rounds=Number(process.env.RMT_TASK_ROUNDS??0)
assert.ok(Number.isSafeInteger(rounds)&&rounds>=0&&rounds<=2880)
const port=rounds?9634:process.env.RMT_PHYSICAL_DIR?9632:process.env.RMT_BACKGROUND_SECONDS?9633:9631
const executable=path.join(dist,'rmt-workbench.exe')
const plugin='task-demo',center='rmt-task-center'
const shell='rmt-workbench-ui.zip',packages=[shell,center+'.zip'].sort()
const artifacts=['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll',...packages.map(f=>'plugins/'+f)]
const digest=async file=>createHash('sha256').update(await readFile(file)).digest('hex')
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const role=id=>'[data-role="'+id+'"]'
const row='.update-row[data-plugin="'+plugin+'"] '
const rpc=(method,params={})=>ui("import('./protocol.js').then(({request})=>request("+
  JSON.stringify(method)+','+JSON.stringify(params)+'))')
const catalog=()=>rpc('tools.catalog')
const snapshot=()=>rpc('tasks.snapshot')
const installed=async()=> (await rpc('updates.status')).plugins.find(p=>p.name===plugin)
const tools=data=>data.tools.filter(t=>t.plugin===plugin)
const task=id=>'.task-row[data-task-id="'+id+'"]'
async function click(selector){
  const el=q(selector)
  await wait(el+'?.getClientRects().length && !'+el+'.disabled && !'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
const button=id=>click(role(id))
async function start(){
  await until('isolated test port',async()=>!(await getTargets(port)).length)
  app=await launch({executable,home,port})
  if(await ui('document.body.classList.contains("collapsed")'))await button('sidebar-toggle')
  await wait(q('[data-task-center]')+'?.getClientRects().length')
}
async function layout(names){
  assert.deepEqual((await readdir(path.join(dist,'plugins'))).sort(),packages)
  assert.deepEqual((await readdir(path.join(home,'plugins'))).sort(),names)
  const data=await catalog()
  assert.deepEqual(data.plugins.map(p=>p.name).sort(),names)
  assert.equal(data.plugins.find(p=>p.name===center)?.enabled,true)
  assert.deepEqual(await rpc('services.list'),[])
  assert.equal(await ui('document.querySelectorAll("iframe[data-workspace]").length'),0)
  return data
}
async function manager(){
  await button('updates')
  await wait(q('#updates')+'.open && !'+q('.updates-body')+'.inert && !!'+q(role('updates-choose')))
}
async function ready(action){
  await wait('!'+q('.updates-body')+'.inert && ('+q(row+role('updates-'+action))+
    '?.getClientRects().length || '+q('.updates-status')+'.dataset.error==="true")')
  const status=await ui(q('.updates-status')+'.textContent')
  assert.equal(await ui(q('.updates-status')+'.dataset.error'),'false',status)
}
async function install({file,version},previous){
  await manager()
  const dom=await app.main.send('DOM.getDocument')
  const picker=await app.main.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
  const result=await app.main.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[file]})
  assert.ok(!result.error,JSON.stringify(result.error))
  await wait('!!'+q(role('updates-trust'))+' && !'+q('.updates-body')+'.inert')
  assert.equal(await ui(q(role('updates-trust'))+'.checked'),false)
  const preview=await ui(q('.updates-body')+'.textContent')
  assert.ok(preview.includes(await digest(file))&&preview.includes(version),preview)
  if(previous)assert.ok(preview.includes(previous.version+' → '+version),preview)
  await button('updates-confirm')
  await ready('enable')
  const pending=await installed()
  assert.equal(pending.origin,'local')
  assert.equal(pending.version,version)
  assert.equal(pending.enabled,false)
  assert.deepEqual(tools(await catalog()),[])
  if(previous){
    assert.equal(pending.previousVersion,previous.version)
    assert.notEqual(pending.stamp,previous.stamp)
  }
  const reviews=app.reviews.length
  await click(row+role('updates-enable'))
  await button('updates-confirm')
  await ready('disable')
  await button('updates-close')
  const active=await installed()
  assert.equal(active.enabled,true)
  assert.equal(active.stamp,pending.stamp)
  assert.ok(app.reviews.slice(reviews).some(r=>r.kind==='enable'&&
    r.text.includes('插件　'+plugin+'\n')&&r.text.includes(active.stamp)),'expected trust review for this installation')
  await layout([center,plugin])
  const tool=await until('discover task-demo after activation',async()=>
    tools(await catalog()).find(t=>t.rawName==='start_demo'))
  assert.ok(tool.definition)
  console.log('PASS ZIP digest, disabled install and explicit trust',plugin,version)
  return {...active,definition:tool.definition}
}

async function run(name,reuse=false){
  if(!reuse){
    await button('extensions')
    await click(role('extension-open')+'[data-plugin="'+plugin+'"][data-view="demo"]')
  }
  await click('#extension-page '+role('widget-run'))
  const status=q('#extension-page '+role('widget-status'))
  await wait('["success","error"].includes('+status+'?.dataset.kind)')
  assert.equal(await ui(status+'.dataset.kind'),'success',await ui(status+'.textContent'))
  assert.match(await ui(q('#extension-page '+role('widget-result'))+'.textContent'),/已启动/)
  await click('[data-task-center]')
  await wait('document.querySelectorAll(".task-active .task-row").length===2')
  const active=await until('SDK task progress',async()=>{
    const {active}=await snapshot()
    if(active.length===2&&active.every(job=>job.step>=2))return active
  })
  assert.notEqual(active[0].id,active[1].id)
  for(const job of active){
    assert.ok(job.external&&job.canStop&&job.source==='plugin:'+plugin)
    assert.equal(job.name,name)
    const el=q('.task-active '+task(job.id))
    await wait(el+'?.dataset.state==="running" && '+el+'.getClientRects().length')
    assert.ok((await ui(el+'.innerText')).includes(name))
  }
  return active.map(job=>job.id)
}
async function monitorPause(a,b){
  const dir=process.env.RMT_PHYSICAL_DIR
  const seconds=dir?7200:Number(process.env.RMT_BACKGROUND_SECONDS)
  assert.ok(Number.isSafeInteger(seconds)&&seconds>0,'RMT_BACKGROUND_SECONDS must be a positive integer')
  const signal=name=>path.join(dir,name)
  async function publish(name,data){
    const tmp=signal(name+'.tmp')
    await writeFile(tmp,JSON.stringify(data))
    await rename(tmp,signal(name))
  }
  const ids=[a,b]
  for(const id of ids){
    await click(task(id)+' '+role('task-pause'))
    await wait(q('.task-active '+task(id))+'?.dataset.state==="paused"')
  }
  async function readPaused(){
    const {active}=await snapshot()
    assert.equal(active.length,2)
    return ids.map(id=>{
      const job=active.find(t=>t.id===id)
      assert.equal(job?.state,'paused',id)
      assert.ok(job.canResume&&Number.isSafeInteger(job.step))
      return {id,step:job.step}
    })
  }
  const tasks=await readPaused()
  const origin=await ui('performance.timeOrigin')
  const pid=app.child.pid
  // Exercise the same reconnect path in unattended runs without suspending
  // the machine. Only an idempotent observation may be retried.
  if(!dir)app.main.close()
  async function sample(){
    let current
    try{current=await readPaused()}
    catch(error){
      if(!app.main.closed||!/(CDP )?connection closed/.test(error.message))throw error
      await app.reconnectObserver()
      assert.equal(app.child.pid,pid)
      assert.equal(await ui('performance.timeOrigin'),origin,'The original document was reloaded')
      console.log('PASS reattached observer to original process and document',pid,origin)
      current=await readPaused()
    }
    assert.deepEqual(current,tasks)
  }
  const start=Date.now(),deadline=start+seconds*1000
  if(dir)await publish('ready.json',{tasks,time:new Date(start).toISOString()})
  let checks=0,next=start+5000
  for(;;){
    const now=Date.now()
    if(dir&&existsSync(signal('cancel')))throw Error('Physical verification cancelled')
    if(dir&&now>=deadline)throw Error('No wake signal within two hours')
    const done=dir?existsSync(signal('wake')):now>=deadline
    if(done||now>=next){
      await sample()
      const status={checks:++checks,time:new Date().toISOString(),elapsedSeconds:Math.floor((Date.now()-start)/1000)}
      if(dir)await publish('heartbeat.json',status)
      if(done||checks===1||checks%12===0)console.log('Both SDK tasks paused',JSON.stringify(status))
      if(done)break
      next=now+5000
    }
    await sleep(Math.min(dir?500:5000,Math.min(next,deadline)-Date.now()))
  }
  await click(task(a)+' '+role('task-resume'))
  await wait(q('.task-active '+task(a))+'?.dataset.state==="running"')
  const step=await until('first task progresses after resume',async()=>{
    const {active}=await snapshot()
    const first=active.find(t=>t.id===a),second=active.find(t=>t.id===b)
    assert.equal(active.length,2)
    assert.equal(second?.state,'paused')
    assert.equal(second.step,tasks[1].step)
    if(first?.state==='running'&&first.step>tasks[0].step)return first.step
  })
  // A host snapshot can arrive before the isolated task center renders it.
  // Confirm both visible progress counters before the next user interaction.
  for(const [id,value] of [[a,step],[b,tasks[1].step]]){
    await wait(q('.task-active '+task(id))+'?.innerText.includes('+JSON.stringify('第 '+value+' 步')+')')
  }
  if(dir)await publish('resumed',{id:a,step,time:new Date().toISOString()})
  console.log('PASS paused task identities and steps preserved, only first task resumed',checks,'checks')
}
async function stop(id){
  await click(task(id)+' '+role('task-stop'))
  await wait(q('.task-history '+task(id))+'?.dataset.state==="stopped"')
  assert.equal((await snapshot()).recent.find(job=>job.id===id)?.state,'stopped')
}
// Keep the upgraded server busy for repeated 30-step runs. The plugin uses
// its own real timers. A second, same-name task is stopped once per round.
async function exercise(rounds){
  const seen=new Set()
  for(let i=1;i<=rounds;i++){
    const [a,b]=await run(updated,true)
    for(const id of [a,b]){
      assert.ok(!seen.has(id),'Task identity reused')
      seen.add(id)
    }
    const [first,second]=i%2?[a,b]:[b,a]
    await click(task(first)+' '+role('task-pause'))
    await wait(q('.task-active '+task(first))+'?.dataset.state==="paused"')
    const paused=(await snapshot()).active.find(t=>t.id===first)
    assert.equal(paused.state,'paused')
    await until('other task advances',async()=>(await snapshot()).active.some(t=>t.id===second&&t.step>=5))
    assert.equal((await snapshot()).active.find(t=>t.id===first).step,paused.step)
    await click(task(first)+' '+role('task-resume'))
    await wait(q('.task-active '+task(first))+'?.dataset.state==="running"')
    await stop(second)
    await app.main.wait(q('.task-history '+task(first))+'?.dataset.state==="success"',{timeout:45000})
    const {active,recent}=await snapshot()
    assert.deepEqual(active,[])
    for(const [id,state] of [[first,'success'],[second,'stopped']]){
      const records=recent.filter(t=>t.id===id)
      assert.equal(records.length,1)
      assert.equal(records[0].state,state)
      if(id===first)assert.equal(records[0].result,'已完成 30 步')
    }
    await button('task-close')
    console.log('PASS active round',i,'of',rounds,new Date().toISOString())
  }
}
async function disable(id){
  await button('task-close')
  await manager()
  await click(row+role('updates-disable'))
  await ready('enable')
  await button('updates-close')
  await wait(q('#extension-page')+'.hidden && !'+q('.view-widgets')+' && '+q(role('extensions'))+'.hidden')
  const data=await catalog()
  assert.deepEqual(tools(data),[])
  assert.equal(data.plugins.find(p=>p.name===plugin).enabled,false)
  await click('[data-task-center]')
  const failed=q('.task-history '+task(id))
  await wait(failed+'?.dataset.state==="error"')
  assert.match(await ui(failed+'.textContent'),/连接已断开/)
  assert.deepEqual((await snapshot()).active,[])
  await button('task-close')
}

try{
  await mkdir(path.join(dist,'plugins'),{recursive:true})
  for(const file of artifacts)await copyFile(path.join(source,file),path.join(dist,file))
  const hashes=()=>Promise.all(artifacts.map(file=>digest(path.join(dist,file))))
  const before=await hashes()
  const [v1,v2]=await taskDemoArchives(base,{upgrade:true})
  await mkdir(home)
  assert.deepEqual(await readdir(home),[])
  await start()
  const clean=await layout([center])
  assert.deepEqual(clean.tools,[])
  assert.deepEqual((await snapshot()).active,[])
  console.log('PASS clean profile, shell and task center only, no bundled services or MCP tools')
  const first=await install(v1)
  const [a,b]=await run(original)
  if(process.env.RMT_PHYSICAL_DIR||process.env.RMT_BACKGROUND_SECONDS)await monitorPause(a,b)
  await stop(a)
  assert.deepEqual((await snapshot()).active.map(t=>t.id),[b])
  await disable(b)
  console.log('PASS public SDK view invocation, visible progress, targeted stop and disconnect cleanup')
  const second=await install(v2,first)
  assert.equal(second.definition,first.definition)
  const stale={plugin,stamp:first.stamp,view:'demo',block:0,definition:first.definition,args:{}}
  const {ticket}=await rpc('views.prepare',{...stale,stamp:second.stamp})
  assert.ok(ticket)
  await rpc('views.cancel',{ticket})
  await assert.rejects(rpc('views.prepare',stale))
  assert.equal((await app.close())?.code,0)
  app=null
  await start()
  await layout([center,plugin])
  const restored=await installed()
  assert.ok(restored.enabled&&restored.version===v2.version&&restored.stamp===second.stamp)
  assert.deepEqual((await snapshot()).active,[])
  const ids=await run(updated)
  for(const id of ids)await stop(id)
  await button('task-close')
  assert.deepEqual((await snapshot()).active,[])
  if(rounds)await exercise(rounds)
  assert.deepEqual(await hashes(),before)
  console.log('PASS independent upgrade, invalidated old caller stamp, restarted new implementation with unchanged host')
}catch(error){
  if(app)console.error(await ui('document.body.innerText.slice(-1300)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-independent-'))
    await rm(base,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
