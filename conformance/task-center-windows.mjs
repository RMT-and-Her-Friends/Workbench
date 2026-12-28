// Real Windows frame, tray callback and WebView2. The local model never
// receives user data. Decline the only tool call before it can write a file.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,nativeWindow,setValue,until} from './windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-center-'))
const port=9468
const macro={kind:'macro',id:'hold',name:'后台等待',parent:null,steps:[
  {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}
]}
let app,answer,count=0
const model=createServer(async(req,res)=>{
  for await(const _ of req){} // consume the request before delaying the reply
  if(++count===1)answer=()=>{
    const call={id:'confirm',type:'function',function:{name:'append_file',
      arguments:JSON.stringify({path:path.join(home,'unused.txt'),content:'test'})}}
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({id:'local',object:'chat.completion',model:'fixture',choices:[
      {index:0,finish_reason:'tool_calls',message:{role:'assistant',content:null,tool_calls:[call]}}
    ]}))
  }
  else if(count===2){res.writeHead(400);res.end()}
  // Keep the last request active until explicitly stopped from the center.
})
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function snapshot(name){
  if(!process.env.RMT_CENTER_SHOTS)return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(process.env.RMT_CENTER_SHOTS,name+'.png'),Buffer.from(result.data,'base64'))
}
const role=name=>'[data-role='+name+']'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const fill=(name,value)=>setValue(app.main,role(name),value)
async function click(name,selector=role(name)){
  const target=el(selector)
  await app.main.wait(target+'?.getClientRects().length && !'+target+'.disabled',{label:name})
  await ui(target+'.click();true')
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
  await app.main.send('Emulation.setDeviceMetricsOverride',{width:760,height:500,deviceScaleFactor:1,mobile:false})
  await wait('innerWidth===760 && '+el('#workbench-side')+'.hidden')
  assert.equal(await ui('document.querySelector(".home-actions").getClientRects().length'),1)
  assert.equal(await ui('document.querySelector("main").scrollHeight>document.querySelector("main").clientHeight'),false)
  await snapshot('home')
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
  await click('macro','[data-macro-id=hold]')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="running"')
  await click('right-sidebar-toggle')
  await key('Escape')
  await wait(el('#workbench-side')+'.hidden')
  assert.equal(await ui(el(role('macro-status'))+'.dataset.state'),'running')
  await click('sidebar-toggle')
  await click('tray','.window-close[title="隐藏到系统托盘"]')
  await until('hidden',()=>nativeWindow(app)==='hidden')
  answer()
  await wait(pending)
  assert.equal(nativeWindow(app,{clickTaskNotification:true}),'hidden')
  await until('restored',()=>nativeWindow(app)==='visible')
  await wait('!!document.querySelector("#macro-tasks[open]")')
  assert.equal(await ui('document.querySelectorAll(".task-active .task-row").length'),2)
  assert.equal(await ui(el(active)+'.dataset.state'),'approval')
  await snapshot('center')
  await click('task-stop-all')
  await wait('!!document.querySelector(".task-history [data-state=stopped]")')
  await click('approval',active+' '+role('task-chat'))
  await wait('document.activeElement.matches(".permission")')
  assert.equal(await ui('document.body.classList.contains("collapsed")'),true)
  assert.equal(count,1)
  console.log('PASS hidden approval, native notification callback, mixed tasks, macro stop scope and approval jump')

  await click('deny-tool')
  await wait('!'+pending)
  await wait(el(role('macro-tasks'))+'.classList.contains("task-failed")')
  await click('macro-tasks')
  await wait('!!document.querySelector(".task-history [data-chat-id][data-state=error]")')
  await click('task-close')
  const skipped=n=>ui(`import('./protocol.js').then(({runtimeEvents})=>{
    for(let i=0;i<${n};i++)runtimeEvents.dispatchEvent(new CustomEvent('macro.skipped',
      {detail:{macroId:'hold',triggerId:'tick',reason:'忙碌'}}))
  })`)
  for(const n of [49,1,450]){
    await skipped(n)
    assert.match(await ui(el(role('macro-tasks'))+'.textContent'),/失败 · 1/)
  }
  await click('macro-tasks')
  await wait('document.querySelector(".task-history [data-state=skipped]").textContent.includes("500")')
  await click('task-close')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    for(let i=0;i<51;i++)runtimeEvents.dispatchEvent(new CustomEvent('macro.skipped',
      {detail:{macroId:'hold',triggerId:'other'+i,reason:'忙碌'}}))
  })`)
  await click('macro-tasks')
  await wait('document.querySelector(".task-history [data-chat-id][data-state=error] [data-role=task-ack]")')
  await click('task-ack')
  assert.doesNotMatch(await ui(el(role('macro-tasks'))+'.textContent'),/失败/)
  await click('task-close')
  console.log('PASS 500 skips coalesce, opening the panel retains failure until explicit acknowledgement')
  await click('new-chat-compact')
  await fill('composer','停止测试')
  await click('send')
  await until('second turn',()=>count===3)
  await click('macro-tasks')
  await click('stop AI',active+' '+role('task-stop'))
  await wait('!!document.querySelector(".task-history [data-chat-id][data-state=stopped]")')
  await click('task-close')
  await click('delete-chat')
  await click('confirm-delete')
  await wait('!document.querySelector("dialog[open]")')
  await click('macro-tasks')
  await wait('!document.querySelector(".task-history [data-chat-id][data-state=stopped]")')
  assert.equal(await ui('document.querySelectorAll(".task-history [data-chat-id][data-state=error]").length'),0)
  await click('task-close')
  console.log('PASS background failure counter, recent errors and independent AI stop')
}catch(error){
  if(app)console.error(await ui('({focus:document.activeElement.dataset.role,active:document.querySelector(".task-list").innerText.slice(0,300),title:document.querySelector(".top").innerText})').catch(()=>null),count)
  throw error
}finally{
  try{await app?.close()}finally{
    model.closeAllConnections()
    model.close()
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
