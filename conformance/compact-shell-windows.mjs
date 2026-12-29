import {buildWorkspace} from './independent-ui.mjs'
import {packageUI} from '../tools/stage-plugins.mjs'
// Use a one-off development signing identity, never a user's installation.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync} from 'node:crypto'
import {mkdir,copyFile,cp,readFile,writeFile,mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,root} from './windows.mjs'

const dir=await mkdtemp(path.join(os.tmpdir(),'replacement-'))
const bin=path.join(dir,'bin'),home=path.join(dir,'profile'),port=9595
const executable=path.join(bin,'rmt-workbench.exe')
const src=path.dirname(process.env.RMT_WORKBENCH_EXE||path.join(root,'target/debug/rmt-workbench.exe'))
await mkdir(path.join(bin,'plugins'),{recursive:true})
for(const f of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(src,f),path.join(bin,f))
for(const f of ['rmt-task-center.zip','rmt-island.zip'])await copyFile(path.join(src,'plugins',f),path.join(bin,'plugins',f))
for(const id of ['macro','chat'])await copyFile(buildWorkspace(dir,id),path.join(bin,'plugins','rmt-'+id+'.zip'))
for(const name of ['rmt-ai-service','rmt-macro-service','rmt-basic'])
  await cp(path.join(src,'plugins',name),path.join(bin,'plugins',name),{recursive:true})
const sign=(...args)=>execFileSync(process.execPath,['tools/sign-release.mjs',...args],{cwd:root,windowsHide:true})
const key=path.join(dir,'fixture.pem'),pkg=path.join(dir,'compact.rmtplugin')
await writeFile(key,generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'}),{flag:'wx'})
await writeFile(path.join(bin,'rmt-test.pub'),sign('public',key))
sign('plugin',path.join(dir,packageUI(path.join(root,'packs/examples/compact-workbench'),dir)),key,pkg)
let app
const ui=expr=>app.main.eval(expr)
const call=(method,params)=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.detail})))")
async function install(data,version,pinned){
  const {ticket,chunk}=await call('updates.begin',{size:data.length,kind:'plugin'})
  for(let offset=0;offset<data.length;offset+=chunk)
    await call('updates.append',{ticket,offset,data:data.subarray(offset,offset+chunk).toString('base64')})
  const preview=await call('updates.preview',{ticket})
  assert.equal(preview.kind,'frontend',JSON.stringify(preview))
  assert.equal(preview.version,version)
  assert.equal(preview.pinned,pinned)
  const installed=await call('updates.install',{ticket})
  assert.ok(!installed?.failure,installed?.failure)
}
try{
  app=await launch({home,port,executable,recovery:true})
  const compact=JSON.parse(await readFile('packs/examples/compact-workbench/plugin.json','utf8'))
  await install(await readFile(pkg),compact.version,false)
  await app.close()
  console.log('PASS install a signed replacement from recovery with no default workbench')
  app=await launch({home,port,executable,readySelector:'#restore'})
  const chat=await app.main.workspace('rmt-chat')
  await chat.wait("!!document.querySelector('[data-role=composer]')")
  await chat.eval("document.querySelector('[data-role=settings]').click();true")
  await chat.wait("!!document.querySelector('#settings[open]')")
  const editor=await app.main.workspace('rmt-macro')
  await editor.wait("!document.querySelector('[data-role=home-example]').disabled")
  await editor.eval("document.querySelector('[data-role=home-example]').click();true")
  await editor.wait("!document.querySelector('[data-role=macro-run]').disabled")
  await editor.eval("document.querySelector('[data-role=macro-run]').click();true")
  await editor.wait("document.querySelector('[data-role=macro-status]').dataset.state==='success'")
  await ui("document.querySelector('.workspace-tabs button').click();true")
  console.log('PASS independently compiled chat and macro workspaces on replacement shell without default layout')
  await app.main.wait("!!document.querySelector('[data-task-center]')")
  await ui("document.querySelector('[data-task-center]').click();true")
  await app.main.wait("!!document.querySelector('.task-center[open] [data-role=island-settings]')")
  await ui("document.querySelector('.task-center').close();document.querySelector('#restore').click();true")
  await app.main.wait("document.querySelector('#status').textContent.includes('已选择默认工作台')")
  await app.close()
  // A damaged default must not shadow recovery. Reinstall the exact ZIP
  // via the same local plugin uploader, without placing it next to the EXE.
  await writeFile(path.join(bin,'plugins/rmt-workbench-ui.zip'),'broken',{flag:'wx'})
  app=await launch({home,port,executable,recovery:true})
  const version=JSON.parse(await readFile('packs/workbench/plugin.json','utf8')).version
  await install(await readFile(path.join(src,'plugins/rmt-workbench-ui.zip')),version,true)
  await app.close()
  app=await launch({home,port,executable})
  assert.ok(await ui("!!document.querySelector('[data-task-center]')"))
  console.log('PASS SDK-only compact shell mounts task center and island, then restores default shell')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(dir),path.resolve(os.tmpdir()))
    assert.ok(path.basename(dir).startsWith('replacement-'))
    await rm(dir,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
