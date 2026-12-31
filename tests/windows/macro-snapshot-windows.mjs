// 使用临时资料和独立桌面。只运行子宏、等待和返回，不产生设备输入。
import assert from 'node:assert/strict'
import {mkdtemp,rm,readFile,readdir} from 'node:fs/promises'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,Cdp,waitTarget,until} from '../helpers/windows.mjs'

assert.ok(process.env.RMT_ARCHITECTURE_DESKTOP&&process.env.RMT_TEST_DISTRIBUTION==='1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-snapshot-'))
const ref=$var=>({$var})
const invoke=(id,mode,saveAs)=>({kind:'call',id,mode,macroId:'child',args:{},linkedPresetId:'stable',saveAs})
const items=[
  {kind:'macro',id:'parent',name:'快照核对',steps:[
    invoke('sync','sync','同步结果'),invoke('spawn','async','任务'),
    {kind:'task',id:'wait',op:'wait',taskId:ref('任务'),saveAs:'异步结果',timeoutMs:15000},
    {kind:'return',id:'finish',value:[ref('同步结果'),ref('异步结果')]}
  ]},
  {kind:'macro',id:'child',name:'取当前参数',action:{enabled:true,
    inputs:[{id:'number',name:'数量',type:'number',default:1}],
    presets:[{id:'stable',name:'常用',args:{数量:7}}]},
    steps:[{kind:'return',id:'read',value:ref('参数.数量')}]}
]
let app,page,install,executable
try{
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  if(process.env.RMT_PACKAGE_PAIR){
    const dir=process.env.RMT_PACKAGE_PAIR
    const meta=JSON.parse(await readFile(path.join(dir,'rmt-version.json')))
    assert.equal(meta.test,true)
    assert.equal(meta.arch,'x64')
    assert.match(meta.version,/^\d+\.\d+\.\d+$/)
    install=await mkdtemp(path.join(os.tmpdir(),'rmt-automation-install-'))
    const zip=path.join(dir,'rmt-workbench-'+meta.version+'-windows-x64.zip')
    execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',zip,'-C',install],{windowsHide:true})
    assert.deepEqual(JSON.parse(await readFile(path.join(install,'rmt-version.json'))),meta)
    for(const file of meta.distribution.files){
      const data=await readFile(path.join(install,file.path))
      assert.equal(createHash('sha256').update(data).digest('hex'),file.sha256,file.path)
    }
    const retired=['rmt-chat','rmt-ai-service','rmt-model-service','rmt-model-settings','rmt-agent-service','rmt-conversation-service','rmt-macro-adapter']
    const names=(await readdir(path.join(install,'plugins'))).map(name=>name.replace(/\.zip$/,''))
    assert.deepEqual(retired.filter(n=>names.includes(n)),[])
    executable=path.join(install,'rmt-workbench.exe')
    assert.ok((await readFile(executable)).includes('RMT-ARCHITECTURE-REVIEW-V1'))
    console.log('完整测试包全新解压及摘要核对通过，旧 AI 组件物理缺席')
  }
  app=await launch({home,port,executable})
  page=await app.main.workspace('rmt-macro')
  await page.wait('document.querySelector("[data-role=home-macro-new]")?.disabled===false')
  const call=(method,params={})=>page.eval(`import('./protocol.js').then(({request})=>request(${JSON.stringify(method)},${JSON.stringify(params)}))`)
  await page.eval(`import('./protocol.js').then(({runtimeEvents})=>{
    window.snapshotEvents={debug:[],done:[],task:[]}
    for(const key in snapshotEvents)runtimeEvents.addEventListener('macro.'+key,({detail})=>snapshotEvents[key].push(detail))
    return true
  })`)
  const save=async(first=false)=>{
    const {revision,library}=await call('macro.open')
    if(first){
      library.settings={...library.settings,backupStop:'Ctrl+Shift+F8'}
      library.items.push(...items)
    }
    else library.items.find(m=>m.id==='child').action.presets[0].args.数量=19
    const result=await call('macro.put',{revision,library,referenceVersion:2,operationId:crypto.randomUUID(),
      ...(first?{created:items.map(m=>m.id)}:{})})
    assert.ok(!result.accessWarning,result.accessWarning)
    return result.revision
  }
  const id='snapshot-run'
  await call('macro.run',{id,macroId:'parent',revision:await save(true),debug:true})
  const pause=await page.wait('snapshotEvents.debug.find(e=>e.id==="snapshot-run"&&e.state==="paused")')
  // 只订阅测试桌面的切换事件，不收集键鼠、文字、截图或控件树。
  const record=(op,extra={})=>call('macro.record',{op,id:'record-check',...extra})
  const overlay=await waitTarget(port,t=>t.type==='page'&&t.url.includes('overlay.localhost'))
  const island=await Cdp.open(overlay.webSocketDebuggerUrl)
  try{
    assert.equal((await record('options')).draftReceipt,true)
    const receipt=crypto.randomUUID()
    const start=await record('start',{receipt,windowId:'desktop',content:{switch:true},sources:[]})
    assert.ok(!start.stopping&&!start.done&&!start.error,JSON.stringify(start))
    await island.wait('!document.hidden&&document.body.textContent.includes("宏录制")')
    const active=await record('status')
    assert.equal(active.done,false)
    assert.ok(active.stopKeys?.includes('Ctrl+Shift+F8'),JSON.stringify(active))
    assert.deepEqual(start.stopKeys,active.stopKeys)
    assert.equal(active.emergency,active.stopKeys.length>0)
    await island.send('Page.setWebLifecycleState',{state:'frozen'})
    try{
      await until('失去持续提示后终止录制',async()=>(await record('status')).done,7500)
      const draft=await record('draft',{receipt})
      assert.ok(Array.isArray(draft.events))
      assert.deepEqual(await record('draft',{receipt}),draft)
      await record('discard',{receipt})
      await assert.rejects(record('draft',{receipt}))
      console.log('通过：原录制可重取草稿，丢弃后不可重取')
    }finally{
      await island.send('Page.setWebLifecycleState',{state:'active'})
    }
    assert.equal(await page.eval('snapshotEvents.done.length'),0)
    console.log('通过：录制与原调试任务并行，提示失联后只停止录制')
  }finally{island.close()}
  await save()
  await call('macro.debug',{id,action:'continue',pauseId:pause.pauseId})
  const done=await page.wait('snapshotEvents.done.find(e=>e.id==="snapshot-run")')
  assert.ok(!done.error&&!done.cancelled,JSON.stringify(done))
  assert.deepEqual(JSON.parse(done.returnValue),[7,19])
  assert.equal(await page.eval('snapshotEvents.task.length'),1)
  console.log('通过：父任务暂停期间更新关联预设，同步返回 7，异步只启动一次并返回 19')
}catch(error){
  console.error(await page?.eval('JSON.stringify(window.snapshotEvents)?.slice(-1800)').catch(()=>null))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  if(install)await rm(install,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
