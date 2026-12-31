import {buildWorkspace} from '../helpers/independent-ui.mjs'
import {packageUI} from '../../tools/stage-plugins.mjs'
// Use a one-off development signing identity, never a user's installation.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync} from 'node:crypto'
import {mkdir,copyFile,cp,readFile,writeFile,mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {installBackground} from '../helpers/background-fixture.mjs'
import {launch,root,until} from '../helpers/windows.mjs'

const dir=await mkdtemp(path.join(os.tmpdir(),'replacement-'))
const bin=path.join(dir,'bin'),home=path.join(dir,'profile'),port=9595
const executable=path.join(bin,'rmt-workbench.exe')
const src=path.dirname(process.env.RMT_WORKBENCH_EXE||path.join(root,'target/debug/rmt-workbench.exe'))
await mkdir(path.join(bin,'plugins'),{recursive:true})
for(const f of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(src,f),path.join(bin,f))
for(const f of ['rmt-task-center.zip','rmt-island.zip'])await copyFile(path.join(src,'plugins',f),path.join(bin,'plugins',f))
for(const id of ['macro'])await copyFile(buildWorkspace(dir,id),path.join(bin,'plugins','rmt-'+id+'.zip'))
for(const name of ['rmt-macro-service','rmt-basic'])
  await cp(path.join(src,'plugins',name),path.join(bin,'plugins',name),{recursive:true})
const sign=(...args)=>execFileSync(process.execPath,['tools/sign-release.mjs',...args],{cwd:root,windowsHide:true})
const key=path.join(dir,'fixture.pem'),pkg=path.join(dir,'compact.rmtplugin')
await writeFile(key,generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'}),{flag:'wx'})
await writeFile(path.join(bin,'rmt-test.pub'),sign('public',key))
sign('plugin',path.join(dir,packageUI(path.join(root,'packs/examples/compact-workbench'),dir)),key,pkg)
let app
const ui=expr=>app.main.eval(expr)
const call=(method,params)=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.detail})))")
async function install(data,version,pinned,reject=false){
  const {ticket,chunk}=await call('updates.begin',{size:data.length,kind:'plugin'})
  for(let offset=0;offset<data.length;offset+=chunk)
    await call('updates.append',{ticket,offset,data:data.subarray(offset,offset+chunk).toString('base64')})
  const preview=await call('updates.preview',{ticket})
  assert.equal(preview.kind,'frontend',JSON.stringify(preview))
  assert.equal(preview.version,version)
  assert.equal(preview.pinned,pinned)
  const installed=await call('updates.install',{ticket})
  if(reject)assert.match(installed?.failure??'',/试运行/)
  else assert.ok(!installed?.failure,installed?.failure)
}
try{
  app=await launch({home,port,executable,recovery:true})
  const {frontend}=await call('updates.status')
  const declared=JSON.parse(await readFile(path.join(src,'rmt-distribution.json'),'utf8')).workbench.name
  assert.equal(frontend.builtinName,declared)
  assert.equal(await ui("document.querySelector('#bundled code').textContent"),declared+'.zip')
  const compact=JSON.parse(await readFile('packs/examples/compact-workbench/plugin.json','utf8'))
  await install(await readFile(pkg),compact.version,false)
  const running=app.child.pid
  await ui("document.querySelector('#refresh').click();true")
  await app.main.wait("!!document.querySelector('#switch:not([hidden])')")
  assert.ok(await ui("!!document.querySelector('#switch:not([hidden])')"),'候选通过试运行后应可在恢复页直接切换')
  await ui("document.querySelector('#switch').click();true")
  await app.main.wait("document.documentElement.dataset.ready==='true'&&!!document.querySelector('#restore')")
  assert.equal(app.child.pid,running)
  assert.equal((await call('updates.status')).frontend.pending,false)
  console.log('同一宿主从恢复入口切换到独立外壳并确认挂载')
  await app.close()
  console.log('PASS install a signed replacement from recovery with no default workbench')
  app=await launch({home,port,executable,readySelector:'#restore'})
  // 这个有效签名的候选只完成握手便谎报就绪，未检查目录、恢复入口或布局。
  const broken=path.join(dir,'broken')
  await cp('packs/examples/compact-workbench',broken,{recursive:true})
  const candidate={...compact,version:'1.3.0'}
  await writeFile(path.join(broken,'plugin.json'),JSON.stringify(candidate))
  await writeFile(path.join(broken,'main.js'),`import {request} from '/sdk/platform/protocol.js'
    await request('updates.handshake',{api:3,requires:['sdk.workbench.v1','plugins.execution.v1','tools.sourcePolicy','tasks.v1']})
    await request('updates.usable',{revision:0})`)
  const badPackage=path.join(dir,'broken.rmtplugin')
  const output=path.join(dir,'candidate')
  await mkdir(output)
  sign('plugin',path.join(output,packageUI(broken,output)),key,badPackage)
  const before=await call('updates.status')
  await install(await readFile(badPackage),candidate.version,false,true)
  const after=await call('updates.status')
  assert.deepEqual(after.frontend,before.frontend)
  assert.deepEqual(after.ui,before.ui)
  assert.equal(await ui("document.querySelector('#restore').isConnected"),true)
  console.log('候选外壳跳过必要检查，保留原外壳和回退记录')
  const editor=await app.main.workspace('rmt-macro')
  await editor.wait("!document.querySelector('[data-role=home-example]').disabled")
  await editor.eval("document.querySelector('[data-role=home-example]').click();true")
  await editor.wait("!document.querySelector('[data-role=macro-run]').disabled")
  await editor.eval("document.querySelector('[data-role=macro-run]').click();true")
  await editor.wait("document.querySelector('[data-role=macro-status]').dataset.state==='success'")
  console.log('PASS independently compiled macro workspace on replacement shell without default layout')
  await app.main.wait("!!document.querySelector('[data-task-center]')")
  await ui("document.querySelector('[data-task-center]').click();true")
  await app.main.wait("!!document.querySelector('.task-center[open] [data-role=island-settings]')")
  await ui("document.querySelector('.task-center').close();document.querySelector('#restore').click();true")
  await app.main.wait("document.querySelector('#status').textContent.includes('已选择默认工作台')")
  await app.close()
  // A damaged default must not shadow recovery. Reinstall the exact ZIP
  // via the same local plugin uploader, without placing it next to the EXE.
  await writeFile(path.join(bin,'plugins',declared+'.zip'),'broken',{flag:'wx'})
  app=await launch({home,port,executable,recovery:true})
  const version=JSON.parse(await readFile('packs/workbench/plugin.json','utf8')).version
  await install(await readFile(path.join(src,'plugins',declared+'.zip')),version,true)
  await app.close()
  const serviceName=installBackground(home)
  app=await launch({home,port,executable})
  const provider=(await call('tools.catalog')).plugins.find(p=>p.name===serviceName)
  assert.ok(provider)
  if(!provider.enabled){
    const grant=await call('plugins.setEnabled',{name:serviceName,stamp:provider.stamp,enabled:true})
    assert.ok(!grant?.failure,grant?.failure)
  }
  const active=async()=>(await call('tasks.snapshot')).active.filter(t=>t.name==='离线传输验证')
  const held=await until('等待第三方后台任务',async()=>(await active())[0])
  const sameJob=async()=>assert.deepEqual((await active()).map(t=>[t.source,t.id]),[[held.source,held.id]])
  assert.ok(await ui("!!document.querySelector('[data-task-center]')"))
  console.log('PASS SDK-only compact shell mounts task center and island, then restores default shell')
  const pid=app.child.pid
  const click=async name=>{
    const el='document.querySelector("[data-role=updates-'+name+']")'
    await app.main.wait(el+'?.disabled===false')
    await ui(el+'.click();true')
  }
  async function activate(){
    await ui("document.querySelector('[data-role=updates]').click();true")
    await click('frontend')
    await click('switch-ui')
    await click('confirm')
  }
  // 试运行能完成，但实际页面未挂载。宿主不能把握手当作成功交接。
  await writeFile(path.join(broken,'main.js'),`import {request} from '/sdk/platform/protocol.js'
    const info=await request('updates.handshake',{api:3,requires:['sdk.workbench.v1','plugins.execution.v1','tools.sourcePolicy','tasks.v1']})
    if(info.trial){
      const catalog=await request('tools.catalog')
      await request('updates.status')
      await request('updates.usable',{revision:catalog.revision})
    }else document.body.dataset.stalled='yes'`)
  const stalled=path.join(dir,'stalled.rmtplugin')
  const second=path.join(dir,'second')
  await mkdir(second)
  sign('plugin',path.join(second,packageUI(broken,second)),key,stalled)
  await install(await readFile(stalled),candidate.version,false)
  await activate()
  await app.main.wait("document.body.dataset.stalled==='yes'")
  await app.main.wait("document.documentElement.dataset.ready==='true'&&!!document.querySelector('[data-task-center]')",{timeout:48000})
  const restored=await call('updates.status')
  assert.equal(restored.ui.activeName,declared)
  assert.equal(restored.frontend.pending,false)
  assert.equal(app.child.pid,pid)
  await sameJob()
  console.log('已握手但未完成挂载，原外壳在同一进程恢复')
  await install(await readFile(pkg),compact.version,false)
  await activate()
  await app.main.wait("document.documentElement.dataset.ready==='true'&&!!document.querySelector('#restore')")
  assert.equal(app.child.pid,pid)
  const changed=await call('updates.status')
  assert.equal(changed.ui.activeName,compact.name)
  assert.equal(changed.frontend.pending,false)
  assert.equal(changed.frontend.previousVersion,version)
  assert.ok(await ui("!!document.querySelector('iframe[data-workspace=rmt-macro]')"))
  await sameJob()
  assert.equal((await call('tasks.control',{id:held.id,source:held.source,action:'stop'})).dispatched,true)
  await until('新外壳停止原后台任务',async()=>!(await active()).length)
  console.log('外壳回退与切换均保留同一后台任务，新外壳可定向停止')
  console.log('从当前工作台热切换至独立实现，宏工作区重新挂载并保留回退版本')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(dir),path.resolve(os.tmpdir()))
    assert.ok(path.basename(dir).startsWith('replacement-'))
    await rm(dir,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
