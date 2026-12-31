// A real external stdio server with its own SDK copy, in a disposable profile.
import assert from 'node:assert/strict'
import {taskDemoArchives} from '../helpers/task-demo-archive.mjs'
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,Cdp,waitTarget,nativeWindow} from '../helpers/windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-task-plugin-')),port=9584,plugin='task-demo'
let app,island
try{
  assert.equal((await getTargets(port)).length,0)
  const [{file:archive}]=await taskDemoArchives(home)
  app=await launch({home,port})
  const ui=expr=>app.main.eval(expr),wait=expr=>app.main.wait(expr)
  await ui("document.querySelector('.workspace-tabs button')?.click();true")
  const call=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
  const catalog=await call('tools.catalog')
  const center='rmt-task-center',display='rmt-island'
  const setEnabled=async(name,enabled)=>{
    const stamp=catalog.plugins.find(p=>p.name===name)?.stamp
    assert.ok(stamp)
    await ui(`import('./protocol.js').then(async m=>{
      await m.request('plugins.setEnabled',${JSON.stringify({name,stamp,enabled})})
    })`)
  }
  const uiDefaults=JSON.parse(await readFile(new URL('../../packs/frontend.json',import.meta.url),'utf8'))
  const frontends=Object.keys(uiDefaults).filter(name=>name!=='rmt-workbench-ui').sort()
  assert.ok(frontends.includes(display)&&frontends.includes(center))
  assert.deepEqual(catalog.plugins.filter(p=>p.enabled&&p.frontend).map(p=>p.name).sort(),frontends)
  assert.ok(catalog.host.capabilities.includes('tasks.v1'))
  const button=async name=>{
    const target='document.querySelector("[data-role='+name+']")'
    await wait(target+'?.getClientRects().length&&!'+target+'.disabled&&!'+target+'.closest("[inert]")')
    await ui(target+'.click();true')
  }
  const install=async(file,name)=>{
    await button('updates')
    await wait('document.querySelector("[data-role=updates-choose]")?.getClientRects().length&&!document.querySelector(".updates-body").inert')
    const dom=await app.main.send('DOM.getDocument')
    const picker=await app.main.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:'[data-role=updates-file]'})
    const upload=await app.main.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[file]})
    assert.ok(!upload.error)
    await button('updates-trust')
    await button('updates-confirm')
    await wait(`document.querySelector(".update-row[data-plugin=${name}] [data-role=updates-disable]")?.getClientRects().length`)
    await button('updates-close')
  }
  await install(archive,plugin)
  const active=await call('plugins.refresh')
  const stamp=active.plugins.find(p=>p.name===plugin).stamp
  console.log('PASS local ZIP installation and explicit plugin trust')
  const tool=active.tools.find(s=>s.plugin===plugin&&s.rawName==='start_demo')
  assert.ok(tool,JSON.stringify(active.servers.filter(s=>s.id.includes(plugin))))
  const {ticket}=await call('views.prepare',{plugin,stamp,view:'demo',block:0,definition:tool.definition,args:{}})
  await call('views.run',{ticket,confirmed:true})
  await ui('window.rmtShowTasks();true')
  await wait('document.querySelectorAll(".task-active .task-row").length===2')
  // The desktop running the test may itself have a fullscreen foreground app.
  // Set the display policy through the plugin before checking native visibility.
  await button('island-settings')
  const fullscreen="document.querySelectorAll('.island-settings input')[1]"
  await wait('!!'+fullscreen)
  assert.equal(await ui(fullscreen+'.checked'),true)
  await ui(fullscreen+".click();document.querySelector('.island-settings button').click();true")
  await wait("!document.querySelector('.island-settings')")
  const jobs=(await call('tasks.snapshot')).active
  assert.ok(jobs.every(t=>t.external&&t.source==='plugin:task-demo'&&t.canStop))
  const [a,b]=jobs.map(t=>t.id)
  assert.notEqual(a,b)
  const row=id=>'document.querySelector('+JSON.stringify('[data-task-id="'+id+'"]')+')'
  const click=async action=>{
    const btn=row(a)+'.querySelector("[data-role=task-'+action+']")'
    await wait('!!'+btn)
    await ui(btn+'.click();true')
  }
  const isOverlay=t=>t.type==='page'&&t.url.includes('overlay.localhost')
  const first=await waitTarget(port,isOverlay)
  await setEnabled(display,false)
  await wait("!document.querySelector('[data-role=island-settings]')")
  assert.equal(await ui('document.querySelectorAll(".task-active .task-row").length'),2)
  await setEnabled(display,true)
  await wait("!!document.querySelector('[data-role=island-settings]')")
  const target=await waitTarget(port,t=>isOverlay(t)&&t.id!==first.id)
  assert.equal((await getTargets(port)).filter(isOverlay).length,1)
  console.log('PASS unload and reload the desktop plugin without interrupting either task')
  island=await Cdp.open(target.webSocketDebuggerUrl)
  const overlay=expr=>island.eval(expr)
  const check=expr=>island.wait(expr,{timeout:6000})
  const shot=async name=>{
    if(!process.env.RMT_CENTER_SHOTS)return
    const {result}=await island.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(process.env.RMT_CENTER_SHOTS,name+'.png'),Buffer.from(result.data,'base64'))
  }
  const current="document.querySelector('main').dataset"
  await check(current+'.id==='+JSON.stringify(a))
  await check("document.querySelector('#count').textContent==='2'")
  assert.equal(nativeWindow(app,{island:true}),'visible')
  await shot('island')
  await overlay("document.querySelector('#count').click();true")
  await check('innerHeight>120')
  await shot('island-list')
  await overlay("document.querySelectorAll('#list button')[1].click();true")
  await check(current+'.id==='+JSON.stringify(b))
  await overlay("document.querySelector('#count').click();document.querySelector('#list button').click();true")
  await check(current+'.id==='+JSON.stringify(a))
  await ui("document.querySelector('.task-center').close();true")
  await setEnabled(center,false)
  await wait("!document.querySelector('.task-center')&&!document.querySelector('[data-task-center]')")
  await check("document.querySelector('#open').disabled")
  await app.main.send('Page.setWebLifecycleState',{state:'frozen'})
  try{
    await overlay("document.querySelector('.pause').click();true")
    await check(current+".state==='paused'")
  }finally{
    await app.main.send('Page.setWebLifecycleState',{state:'active'})
  }
  console.log('PASS native task feed and control with the entire shell page frozen')
  assert.deepEqual((await call('tasks.snapshot')).active.map(t=>t.id),[a,b])
  await setEnabled(center,true)
  await wait("document.querySelectorAll('[data-task-center]').length===1")
  await check("!document.querySelector('#open').disabled")
  console.log('PASS pause from island with task center unloaded, then remount task center')
  await overlay("document.querySelector('#open').click();true")
  await wait("document.querySelector('.task-center').open&&document.activeElement.dataset.taskId==="+JSON.stringify(a))
  console.log('PASS independent island, expansion, selection, pause and focus on the matching task')

  await wait(row(a)+'.dataset.state==="paused"')
  assert.equal(await ui(row(b)+'.dataset.state'),'running')
  await click('resume')
  await wait(row(a)+'.dataset.state==="running"')
  await check(current+".state==='running'&&!!document.querySelector('.stop')")
  await overlay("document.querySelector('.stop').click();true")
  await wait(row(a)+'?.dataset.state==="stopped"')
  assert.equal(await ui(row(b)+'.dataset.state'),'running')
  await call('plugins.setEnabled',{name:plugin,stamp,enabled:false})
  await wait(row(b)+'?.dataset.state==="error"')
  assert.match(await ui(row(b)+'.textContent'),/连接已断开/)
  assert.equal((await call('tasks.snapshot')).active.length,0)
  await check(current+".state==='error'")
  await shot('island-error')
  await ui("document.querySelector('[data-role=island-settings]').click();true")
  await wait("!!document.querySelector('.island-settings[open]')")
  if(process.env.RMT_CENTER_SHOTS){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(process.env.RMT_CENTER_SHOTS,'island-settings.png'),Buffer.from(result.data,'base64'))
  }
  await ui("document.querySelector('.island-settings input').click();true")
  await check("document.querySelector('main').hidden")
  assert.equal(nativeWindow(app,{island:true}),'hidden')
  await ui("document.querySelector('.island-settings button').click();true")
  console.log('PASS SDK plugin discovery, independent controls, terminal results and disconnect cleanup')
  await setEnabled(center,false)
  await setEnabled(display,false)
  await call('updates.uninstall',{name:display,stamp:catalog.plugins.find(p=>p.name===display).stamp})
  island.close()
  island=null
  await app.close()
  app=await launch({home,port})
  await ui("document.querySelector('.workspace-tabs button')?.click();true")
  const after=await call('tools.catalog')
  assert.equal(after.plugins.find(p=>p.name===center).enabled,false)
  assert.ok(!after.plugins.some(p=>p.name===display))
  assert.equal(await ui("!!document.querySelector('[data-task-center]')"),false)
  console.log('PASS restart respects disabled and uninstalled UI plugins')
  const bin=path.dirname(process.env.RMT_WORKBENCH_EXE||path.join(root,'target/debug/rmt-workbench.exe'))
  await install(path.join(bin,'plugins',display+'.zip'),display)
  await button('updates')
  await button('updates-settings')
  await wait("!!document.querySelector('.island-settings[open]')")
  assert.equal(await ui("document.querySelector('.island-settings input').checked"),false)
  await ui("document.querySelector('.island-settings button').click();true")
  await button('updates-close')
  assert.equal(await ui("!!document.querySelector('[data-task-center]')"),false)
  console.log('PASS reinstall the standalone island ZIP and configure it without a task center')
}catch(e){
  console.error((await getTargets(port)).map(t=>[t.title,t.url.slice(0,100)]))
  console.error(await island?.eval('[document.title,document.body.innerText,innerWidth,innerHeight]').catch(()=>null))
  throw e
}finally{
  island?.close()
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:5,retryDelay:200})
}
