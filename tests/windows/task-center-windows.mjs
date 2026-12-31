import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import {trustFixtureMacro} from '../helpers/windows.mjs'
import assert from 'node:assert/strict'
import {access,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,nativeWindow,setValue,until,Cdp,waitTarget} from '../helpers/windows.mjs'

const panelOnly=process.argv.includes('--panel-only')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-center-'))
const port=9468
const macro={kind:'macro',id:'hold',name:'后台等待',parent:null,steps:[
  {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}
]}
let app,page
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
try{
  assert.equal((await getTargets(port)).length,0)
  await mkdir(createMacroStore(home))
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[macro]}))
  app=await launch({home,port})
  page=app.main
  await ui(`window.taskErrors=[]
    addEventListener('error',e=>taskErrors.push(e.error?.stack||e.message))
    addEventListener('unhandledrejection',e=>taskErrors.push(e.reason?.stack||String(e.reason)));true`)
  await app.main.send('Emulation.setDeviceMetricsOverride',{width:760,height:500,deviceScaleFactor:1,mobile:false})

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
  if(app)console.error(await ui('({taskErrors,close:document.querySelector(".window-close")?.title,focus:document.activeElement.dataset.role,active:document.querySelector(".task-list").innerText.slice(0,300),title:document.querySelector(".top").innerText})').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
