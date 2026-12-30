import {trustFixtureMacro} from './windows.mjs'
// Real Windows frame, tray callback and WebView2. The local model never
// receives user data. Decline the only tool call before it can write a file.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {access,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,nativeWindow,setValue,until,Cdp,waitTarget} from './windows.mjs'

const panelOnly=process.argv.includes('--panel-only')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-center-'))
const port=9468
const macro={kind:'macro',id:'hold',name:'后台等待',parent:null,steps:[
  {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}
]}
let app,answer,count=0,page,chat,macroPage
const prompts=[]
const file=path.join(home,'unused.txt')
const model=createServer(async(req,res)=>{
  const chunks=[]
  for await(const part of req)chunks.push(part)
  const {messages}=JSON.parse(Buffer.concat(chunks))
  prompts.push(messages.findLast(message=>message.role==='user')?.content)
  if(++count===1)answer=()=>{
    const call={id:'confirm',type:'function',function:{name:'append_file',
      arguments:JSON.stringify({path:file,content:'test'})}}
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({id:'local',object:'chat.completion',model:'fixture',choices:[
      {index:0,finish_reason:'tool_calls',message:{role:'assistant',content:null,tool_calls:[call]}}
    ]}))
  }
  // Only an independently requested turn can run after the denial.
  // Leave it pending until the user explicitly stops it from the center.
  else if(count!==2||prompts.at(-1)!=='停止测试'){res.writeHead(400);res.end()}
})
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function snapshot(name){
  if(!process.env.RMT_CENTER_SHOTS)return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(process.env.RMT_CENTER_SHOTS,name+'.png'),Buffer.from(result.data,'base64'))
}
const role=name=>'[data-role='+name+']'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const fill=(name,value)=>setValue(page,role(name),value)
async function click(name,selector=role(name)){
  const target=el(selector)
  await page.wait(target+'?.getClientRects().length && !'+target+'.disabled',{label:name})
  await ui(target+'.click();true')
  if(name==='task-close')await wait('!document.querySelector("#macro-tasks[open]")')
  if(name==='macro-tasks')await wait('!!document.querySelector("#macro-tasks[open]")')
}
async function key(key,modifiers=0){
  for(const type of ['rawKeyDown','keyUp'])await app.main.send('Input.dispatchKeyEvent',{
    type,key,code:key,modifiers,windowsVirtualKeyCode:key==='Tab'?9:27
  })
}
const active='.task-active [data-chat-id]'
const pending=el(role('macro-tasks'))+'.classList.contains("task-waiting")'
try{
  assert.equal((await getTargets(port)).length,0)
  await mkdir(path.join(home,'macros'))
  await writeFile(path.join(home,'macros/library.json'),JSON.stringify({version:1,items:[macro]}))
  model.listen(0,'127.0.0.1')
  await once(model,'listening')
  app=await launch({home,port})
  page=app.main
  await ui(`window.taskErrors=[]
    addEventListener('error',e=>taskErrors.push(e.error?.stack||e.message))
    addEventListener('unhandledrejection',e=>taskErrors.push(e.reason?.stack||String(e.reason)));true`)
  await app.main.send('Emulation.setDeviceMetricsOverride',{width:760,height:500,deviceScaleFactor:1,mobile:false})
  chat=page=await app.main.workspace('rmt-chat')
  await app.main.wait('innerWidth===760')
  await wait('innerWidth<=1040 && '+el('#workbench-side')+'.hidden')
  assert.equal(await ui('document.querySelector("[data-role=composer]").getClientRects().length'),1)
  assert.equal(await ui('document.querySelector("main").scrollHeight>document.querySelector("main").clientHeight'),false)
  await snapshot('home')
  await wait('!'+el(role('composer'))+'.disabled')
  await fill('composer','暂存，不能误发送')
  await click('right-sidebar-toggle')
  await wait('document.activeElement.matches("[data-role=chat-tools-tab]")')
  await key('Tab',8)
  await wait('document.activeElement.matches("[data-role=side-tool-manage]")')
  await key('Tab')
  await wait('document.activeElement.matches("[data-role=chat-tools-tab]")')
  for(let step=1;step<=30;step++){
    await key('Tab')
    assert.equal(await ui(`new Promise(resolve=>requestAnimationFrame(()=>{
      const item=document.activeElement, box=item.getBoundingClientRect()
      const hit=document.elementFromPoint(box.x+box.width/2,box.y+box.height/2)
      resolve(!!item.closest('#workbench-side')&&item.contains(hit))
    }))`),true,'visible focus after Tab '+step)
  }
  await key('Escape')
  await wait(el('#workbench-side')+'.hidden && document.activeElement.matches("[data-role=right-sidebar-toggle]")')
  assert.equal(await ui(el(role('composer'))+'.value'),'暂存，不能误发送')
  await fill('composer','')
  console.log('PASS 760×500 sidebar cycles both Tab directions, Escape restores focus')

  page=app.main
  // An unrelated provider uses the same runtime and the unmodified task panel.
  await ui(`import('./task-runtime.js').then(({taskService})=>{
    const runs=['transfer-a','transfer-b'].map(id=>({id,state:'running',step:1}))
    const controls=[]
    const provider=taskService.register('fixture.transfer',{
      describe:job=>({name:'同名传输',kind:'文件传输',state:job.state,step:job.step,
        canStop:!job.locked&&job.state!=='stopping',
        canPause:job===runs[1]&&job.state==='running',canResume:job.state==='paused'}),
      control(job,action){
        controls.push([job.id,action])
        job.state={pause:'paused',resume:'running',stop:'stopping'}[action]
        provider.update(job)
      }
    })
    window.transferTest={runs,provider,controls,states:[]}
    // Repainting a provider's controls can deliver the same immutable host
    // snapshot. A different snapshot must always carry a newer revision.
    transferTest.off=taskService.subscribe(s=>transferTest.states.push(s))
    runs.forEach(provider.update)
    return true
  })`)
  const admitted='transferTest.states.at(-1).active.filter(row=>row.source==="fixture.transfer")'
  await wait(admitted+'.length===2')
  const publicIds=await ui('Object.fromEntries('+admitted+'.map(t=>[t.runId,t.id]))')
  assert.deepEqual(Object.keys(publicIds).sort(),['transfer-a','transfer-b'])
  assert.notEqual(publicIds['transfer-a'],publicIds['transfer-b'])
  const transfer=id=>'.task-active [data-task-id="'+publicIds['transfer-'+id]+'"]'
  await click('macro-tasks')
  await wait(el(transfer('b'))+'?.dataset.state==="running"')
  assert.equal(await ui(el(transfer('a')+' '+role('task-pause'))+'===null'),true)
  // Hold the actual shell nodes across a frame flush. Replacing a button in
  // the hidden plugin loses an in-flight click even if its label is unchanged.
  const control=(id,action)=>el(transfer(id)+' '+role('task-'+action))
  const stopA=control('a','stop'),pauseB=control('b','pause'),stopB=control('b','stop')
  const progress=async(id,step,locked=false)=>{
    await ui(`transferTest.provider.update(Object.assign(transferTest.runs[${id==='a'?0:1}],{step:${step},locked:${locked}}));true`)
    await wait(el(transfer(id)+' .task-heading small')+'?.textContent==="第 '+step+' 步"')
  }
  await ui(`Object.assign(transferTest,{stopA:${stopA},pauseB:${pauseB},stopB:${stopB}});transferTest.stopA.focus();true`)
  // This exercises layout changes in WebView2 only. The physical display
  // test records actual per-monitor DPI separately.
  // Choose an extent with integral CSS and device pixels at all three scales.
  for(const deviceScaleFactor of [1.25,1.5,2,1]){
    const width=deviceScaleFactor===1?760:1680/deviceScaleFactor
    const height=deviceScaleFactor===1?500:1080/deviceScaleFactor
    const metrics=await app.main.send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor,mobile:false})
    assert.ok(!metrics.error,metrics.error?.message)
    const observed=await ui('new Promise(ok=>requestAnimationFrame(()=>ok([innerWidth,innerHeight,devicePixelRatio])))')
    console.log('Requested and observed metrics',[width,height,deviceScaleFactor],observed)
    assert.deepEqual(observed.slice(0,2),[width,height])
    assert.ok(Math.abs(observed[2]-deviceScaleFactor)<1e-6)
    await wait(`[transferTest.stopA,transferTest.pauseB,transferTest.stopB].every(button=>{
      const box=button.getBoundingClientRect()
      return box.width>0&&box.height>0&&box.left>=0&&box.top>=0&&box.right<=innerWidth&&box.bottom<=innerHeight&&
        button.contains(document.elementFromPoint(box.x+box.width/2,box.y+box.height/2))
    })`)
    assert.ok(await ui('document.activeElement===transferTest.stopA'))
  }
  console.log('PASS WebView2 simulated 125%, 150%, 200% and 100% layout, focus and hit testing')
  await progress('a',2)
  await progress('b',2)
  assert.ok(await ui(`transferTest.stopA===${stopA}&&document.activeElement===transferTest.stopA&&transferTest.pauseB===${pauseB}`))
  await ui('transferTest.pauseB.click();true')
  await wait(el(transfer('b'))+'.dataset.state==="paused"')
  await click('resume transfer B',transfer('b')+' '+role('task-resume'))
  await wait(el(transfer('b'))+'.dataset.state==="running"')
  await progress('b',3)
  assert.ok(await ui(`transferTest.stopB===${stopB}&&transferTest.pauseB!==${pauseB}`))
  await progress('b',4,true)
  assert.equal(await ui(stopB),null)
  await progress('b',5)
  assert.ok(await ui(`!!${stopB}&&transferTest.stopB!==${stopB}&&!transferTest.stopB.isConnected`))
  // A re-grant must not reactivate retired IDs. The still-live control uses
  // the current revision, which the SDK requires for a frontend provider.
  await ui('transferTest.stopB.click();transferTest.pauseB.click();transferTest.stopA.click();true')
  await wait(el(transfer('a'))+'?.dataset.state==="stopping"')
  assert.equal(await ui(el(transfer('b'))+'.dataset.state'),'running')
  assert.deepEqual(await ui('transferTest.controls'),[['transfer-b','pause'],['transfer-b','resume'],['transfer-a','stop']])
  console.log('PASS task controls survive progress, use current revisions and reject retired button IDs')
  await click('island-settings')
  await wait('!!document.querySelector(".island-settings[open]")')
  await ui('document.querySelector(".island-settings button.primary").click();true')
  await wait('!document.querySelector(".island-settings")')
  await click('task-close')
  await ui(`transferTest.provider.finish(transferTest.runs[0],{state:'success'})
    transferTest.provider.finish(transferTest.runs[1],{state:'success'});true`)
  await click('macro-tasks')
  await wait('document.querySelectorAll(".task-history [data-state=success]").length===2')
  const revisions=await ui(`(()=>{
    transferTest.off()
    const distinct=transferTest.states.filter((s,i,a)=>s!==a[i-1])
    return distinct.map(s=>s.revision)
  })()`)
  assert.ok(revisions.length>=4&&revisions.every((v,i,a)=>!i||v>a[i-1]),JSON.stringify(revisions))
  await click('task-close')
  console.log('PASS independent third provider, scoped stop, natural completion and resubscription')

  page=chat
  await click('settings')
  await fill('base','http://127.0.0.1:'+model.address().port+'/v1')
  await fill('model','fixture')
  await click('save-settings')
  await wait('!document.querySelector("#settings[open]")')
  await click('tool-toggle')
  await click('append','input[data-tool=append_file]')
  await click('tool-done')
  await fill('composer','审批测试')
  await click('send')
  await until('local request',()=>!!answer)
  macroPage=page=await app.main.workspace('rmt-macro')
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  await click('macro','[data-macro-id=hold]')
  await trustFixtureMacro(ui,'hold')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="running"')
  page=app.main
  await wait("taskErrors.length||import('./task-runtime.js').then(({taskService})=>taskService.snapshot().active.some(t=>t.source==='macro'&&t.state==='running'))")
  assert.deepEqual(await ui('taskErrors'),[])
  page=macroPage
  if(await ui(el('#workbench-side')+'.hidden'))await click('right-sidebar-toggle')
  await wait('document.activeElement.matches("[data-role=macro-actions-tab]")')
  await key('Escape')
  await wait(el('#workbench-side')+'.hidden')
  assert.equal(await ui(el(role('macro-status'))+'.dataset.state'),'running')
  await click('sidebar-toggle')
  page=app.main
  if(!panelOnly){
    await click('tray','.window-close[title="隐藏到系统托盘"]')
    await until('hidden',()=>nativeWindow(app)==='hidden')
  }
  answer()
  await wait(pending)
  if(panelOnly){
    const target=await waitTarget(port,t=>t.type==='page'&&t.url.includes('overlay.localhost'))
    const island=await Cdp.open(target.webSocketDebuggerUrl)
    try{
      await island.wait("document.querySelector('main').dataset.state==='approval'&&!!document.querySelector('.review')")
      assert.equal(await island.eval("document.querySelector('#count').textContent"),'2')
      if(process.env.RMT_CENTER_SHOTS){
        const {result}=await island.send('Page.captureScreenshot',{format:'png'})
        await writeFile(path.join(process.env.RMT_CENTER_SHOTS,'island-approval.png'),Buffer.from(result.data,'base64'))
      }
      await island.eval("document.querySelector('.review').click();true")
      await wait('document.activeElement.dataset.state==="approval"')
      console.log('PASS island prioritizes approval and opens the correct row')
    }finally{island.close()}
  }
  else{
    assert.equal(nativeWindow(app,{clickTaskNotification:true}),'hidden')
    await until('restored',()=>nativeWindow(app)==='visible')
    console.log('PASS hidden approval and native notification callback')
  }
  await wait('!!document.querySelector("#macro-tasks[open]")')
  assert.equal(await ui('document.querySelectorAll(".task-active .task-row").length'),2)
  assert.equal(await ui(el(active)+'.dataset.state'),'approval')
  await snapshot('center')
  if(process.argv.includes('--reconnect')){
    const runs=()=>ui("import('./protocol.js').then(async ({request})=>(await request('tasks.snapshot',{})).active.map(t=>[t.id,t.state]).sort())")
    const before=await runs()
    await ui("window.beforeReload=true;setTimeout(()=>location.reload(),10);true")
    await wait("!window.beforeReload&&document.documentElement.dataset.ready==='true'")
    await wait(pending)
    assert.deepEqual(await runs(),before)
    chat=await app.main.workspace('rmt-chat',{select:false})
    await click('macro-tasks')
    await wait(el(active)+'.dataset.state==="approval"')
    console.log('PASS active macro and pending AI approval retain their IDs after reload')
  }
  await click('task-stop-all')
  await wait('!!document.querySelector(".task-history [data-state=stopped]")')
  // Exercise both orders of the handoff. Keep the chat frame inert until the
  // approval target has rendered, then repeat through ordinary shell navigation.
  const chatFrame=el('iframe[title=rmt-chat]')
  async function revealApproval(){
    const pos=await ui('(()=>{const b='+el(active+' '+role('task-chat'))+';b.scrollIntoView({block:"center"});const r=b.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()')
    for(const type of ['mousePressed','mouseReleased'])
      await app.main.send('Input.dispatchMouseEvent',{...pos,type,button:'left',clickCount:1})
    await wait('!'+chatFrame+'.hidden && !document.querySelector("#macro-tasks[open]")')
    page=chat
  }
  await ui(chatFrame+'.inert=true')
  await revealApproval()
  await wait('!!document.querySelector(".permission[tabindex]")')
  await ui('new Promise(resolve=>requestAnimationFrame(()=>resolve(true)))')
  assert.equal(await ui('document.hasFocus()'),false)
  await app.main.eval(chatFrame+'.inert=false;'+chatFrame+'.focus();true')
  const focused='document.hasFocus() && document.activeElement.matches(".permission")'
  await wait(focused)
  await app.main.workspace('rmt-macro')
  page=app.main
  await click('macro-tasks')
  await wait(el(active)+'.dataset.state==="approval"')
  await revealApproval()
  await wait(focused)
  assert.equal(await ui('document.querySelector(".permission").getClientRects().length'),1)
  assert.equal(count,1)
  console.log('PASS mixed tasks, macro stop scope and approval focus with delayed and normal activation')

  await click('deny-tool')
  page=app.main
  await wait('!'+pending)
  await wait(el(role('macro-tasks'))+'.classList.contains("task-failed")')
  await click('macro-tasks')
  await wait('!!document.querySelector(".task-history [data-chat-id][data-state=error]")')
  await click('task-close')
  // Synthetic activity from a third provider exercises the generic history
  // coalescer. Real macro skips are asserted in trigger-gate-windows.
  const skipped=(n,unique=false)=>ui(`import('./protocol.js').then(async({request})=>{
    for(let i=0;i<${n};i++)await request('tasks.report',{op:'activity',source:'test',state:'skipped',
      id:${unique}?'other'+i:'tick',name:'计时',kind:'定时',result:'忙碌'})
  })`)
  for(const n of [49,1,450]){
    await skipped(n)
    assert.match(await ui(el(role('macro-tasks'))+'.textContent'),/失败 · 1/)
  }
  await click('macro-tasks')
  await wait('document.querySelector(".task-history [data-state=skipped]")?.textContent.includes("500")')
  await click('task-close')
  await skipped(51,true)
  await click('macro-tasks')
  await wait('document.querySelector(".task-history [data-chat-id][data-state=error] [data-role=task-ack]")')
  await click('task-ack')
  await wait('!'+el(role('macro-tasks'))+'.classList.contains("task-failed")')
  assert.doesNotMatch(await ui(el(role('macro-tasks'))+'.textContent'),/失败/)
  await click('task-close')
  console.log('PASS 500 skips coalesce, opening the panel retains failure until explicit acknowledgement')
  assert.deepEqual(prompts,['审批测试'],'denial ends the original turn')
  await assert.rejects(access(file),{code:'ENOENT'})
  page=chat
  await click(await ui('document.body.classList.contains("collapsed")')?'new-chat-compact':'new-chat')
  await fill('composer','停止测试')
  await click('send')
  await until('second independent turn',()=>count>=2)
  assert.deepEqual(prompts,['审批测试','停止测试'])
  page=app.main
  await click('macro-tasks')
  await click('stop AI',active+' '+role('task-stop'))
  await wait('!!document.querySelector(".task-history [data-chat-id][data-state=stopped]")')
  await click('task-close')
  page=chat
  await click('delete-chat')
  await click('confirm-delete')
  await wait('!document.querySelector("dialog[open]")')
  page=app.main
  await click('macro-tasks')
  await wait('!document.querySelector(".task-history [data-chat-id][data-state=stopped]")')
  assert.equal(await ui('document.querySelectorAll(".task-history [data-chat-id][data-state=error]").length'),0)
  await click('task-close')
  assert.equal(count,2)
  await assert.rejects(access(file),{code:'ENOENT'})
  console.log('PASS denial without a follow-up or file, background failure counter and independent AI stop')
 }catch(error){
  if(app)console.error(await app.main.eval('[document.activeElement.outerHTML.slice(0,150),document.hasFocus(),!!document.querySelector("dialog[open]")]'))
  if(page&&page!==app?.main)console.error(await ui('[document.hasFocus(),document.querySelector(".permission")?.closest("[inert]")?.className,document.activeElement.outerHTML.slice(0,120),document.querySelector(".permission")?.outerHTML.slice(0,170),document.body.innerText.slice(0,100)]').catch(()=>null))
  page=app?.main
  if(app)console.error(await ui(`import('./task-runtime.js').then(({taskService})=>{
    const {active,failures}=taskService.snapshot()
    return {active:active.map(t=>[t.source,t.state]),failures:failures.map(t=>[t.source,t.result]),
      macro:document.querySelector('[data-role=macro-status]')?.textContent}
  })`).catch(()=>null))
  if(app&&!panelOnly)console.error(await app.main.eval(`import('./protocol.js').then(async ({request})=>
    (await request('journal.list',{source:'app'})).items.filter(item=>item.message.includes('托盘')))`).catch(()=>null))
  if(app)console.error(await ui('({taskErrors,close:document.querySelector(".window-close")?.title,focus:document.activeElement.dataset.role,active:document.querySelector(".task-list").innerText.slice(0,300),title:document.querySelector(".top").innerText})').catch(()=>null),count)
  throw error
}finally{
  try{await app?.close()}finally{
    model.closeAllConnections()
    model.close()
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
