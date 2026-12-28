// No production signing keys, user profile or live install. Exercise the real
// WebView2 file control and ship a distinct index to catch mixed asset sources.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync} from 'node:crypto'
import {copyFile,cp,mkdir,mkdtemp,readFile,rename,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'

if(process.platform!=='win32'||process.env.RMT_RELEASE_PUBLIC_KEY){
  console.log('SKIP updates fixture needs an unpinned Windows development build')
  process.exit(0)
}
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-updates-'))
const bin=path.join(base,'bin'),home=path.join(base,'home'),port=9487
const original=process.env.RMT_WORKBENCH_EXE||path.resolve('target/debug/rmt-workbench.exe')
const key=path.join(base,'test.pem')
const sign=(...args)=>execFileSync(process.execPath,['tools/sign-release.mjs',...args],{windowsHide:true})
const read=async file=>JSON.parse(await readFile(file,'utf8'))
async function zip(folder,version,...extra){
  const file=path.join(folder,'plugin.json')
  await writeFile(file,JSON.stringify({...await read(file),version}))
  const archive=path.join(base,version+'.zip')
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-a','-cf',archive,'plugin.json','mcp.json',...extra],
    {cwd:folder,windowsHide:true})
  return archive
}
let app
const ui=expr=>app.main.eval(expr)
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const role=name=>'[data-role="'+name+'"]'
const status=()=>ui("import('./protocol.js').then(({request})=>request('updates.status'))")
const plugin=async(name='file-events')=>(await status()).plugins.find(p=>p.name===name)
const wait=expr=>app.main.wait(expr)
async function click(name,selector=role(name)){
  const e=q(selector)
  await wait(e+'?.getClientRects().length && !'+e+'.disabled && !'+e+'.closest("[inert]")')
  await ui(e+'.click();true')
}
const button=(name,plugin)=>click('updates-'+name,plugin?'.update-row[data-plugin="'+plugin+'"] '+role('updates-'+name):undefined)
async function idle(error=false){
  await wait('!'+q('.updates-body')+'.inert')
  const el=q('.updates-status')
  assert.equal(await ui(el+'.dataset.error'),String(error),await ui(el+'.textContent'))
}
async function choose(file,error=false){
  await wait('!'+q('.updates-body')+'.inert')
  // Match the chooser button, including selecting the same ZIP after rollback.
  await ui(q(role('updates-file'))+'.value=""')
  const {result:{root}}=await app.main.send('DOM.getDocument')
  const {result:{nodeId}}=await app.main.send('DOM.querySelector',{nodeId:root.nodeId,selector:role('updates-file')})
  const reply=await app.main.send('DOM.setFileInputFiles',{nodeId,files:[file]})
  assert.ok(!reply.error,JSON.stringify(reply.error))
  await idle(error)
}
async function confirm(){
  await button('confirm')
  await idle()
}
async function start(readyTimeout){
  if(app){await app.close();app=null}
  const {getTargets,launch,until}=await import('./windows.mjs')
  await until('test port available',async()=>!(await getTargets(port)).length)
  try{
    app=await launch({home,port,readyTimeout})
  }catch(error){
    console.error('UI state',await read(path.join(home,'frontend','state.json')).catch(()=>null))
    throw error
  }
  await until('UI acknowledged',async()=>!(await status()).frontend.pending)
  await click('updates')
  await idle()
}

try{
  await mkdir(bin)
  process.env.RMT_WORKBENCH_EXE=path.join(bin,'rmt-workbench.exe')
  await copyFile(original,process.env.RMT_WORKBENCH_EXE)
  const basic=path.join(bin,'plugins','rmt-basic')
  await cp(path.join(path.dirname(original),'plugins','rmt-basic'),basic,{recursive:true})
  const first=(await read(path.join(basic,'plugin.json'))).version
  const {privateKey}=generateKeyPairSync('ed25519')
  await writeFile(key,privateKey.export({format:'pem',type:'pkcs8'}),{mode:0o600})
  await writeFile(path.join(bin,'rmt-release.pub'),sign('public',key))
  const fixture=path.join(base,'example')
  await cp('examples/file-events',fixture,{recursive:true})
  const v1=await zip(fixture,'1.1.0','server.mjs')
  const v2=await zip(fixture,'1.2.0','server.mjs')
  await start()
  const prefs=path.join(home,'plugins.enabled.json')
  assert.equal((await plugin('rmt-basic')).enabled,true)
  await button('disable','rmt-basic')
  await confirm()
  await app.close()
  app=null
  const savedPrefs=await readFile(prefs)
  await writeFile(prefs,'{')
  await start()
  assert.equal((await plugin('rmt-basic')).enabled,false)
  assert.equal(await readFile(prefs,'utf8'),'{')
  assert.match(await ui(q('[data-role=plugins]')+'.textContent'),/plugins\.enabled\.json/)
  await writeFile(prefs,savedPrefs)
  await button('enable','rmt-basic')
  await confirm()
  assert.equal((await plugin('rmt-basic')).enabled,true)
  console.log('PASS corrupted settings keep bundled plugins off and preserve the damaged file')
  assert.ok(await ui(`(()=>{
    const nav=document.querySelector('.nav-bottom')
    nav.style.width='198px'
    const fits=[nav,...nav.querySelectorAll('button')].every(el=>el.scrollWidth<=el.clientWidth+1)
    nav.style.removeProperty('width')
    return fits
  })()`),'buttons fit the narrowest navigation rail')
  await choose(v1)
  await confirm()
  assert.equal((await plugin()).enabled,false)
  await button('enable','file-events')
  await confirm()
  assert.equal((await plugin()).enabled,true)
  const guides=()=>ui('[...document.querySelectorAll(".plugin-guide[data-plugin=file-events] strong")].map(el=>el.textContent).sort()')
  assert.deepEqual(await guides(),['文件标签','监听文件变化'].sort())
  await button('close')
  await click('macro-new')
  await click('macro-add')
  await click('label','[data-macro-tool$="__file_label"]')
  await wait('!!'+q('[data-editor=slider]')+' && !!'+q('[data-editor=color]'))
  assert.deepEqual(await ui('[...document.querySelectorAll(".mf-section")].map(el=>el.textContent)'),['标签内容','外观'])
  const values=()=>ui('["size","color"].map(k=>document.querySelector("[data-param="+k+"]").value)')
  const old=await values()
  await click('macro-preset')
  assert.deepEqual(await values(),['24','#c85036'])
  await click('macro-undo')
  assert.deepEqual(await values(),old)
  console.log('PASS ZIP install, explicit trust, plugin form controls, grouped fields, one-step preset undo')
  await click('updates')
  await choose(v2)
  await confirm()
  assert.equal((await plugin()).enabled,false)
  assert.equal((await plugin()).version,'1.1.0')
  assert.deepEqual(await guides(),[])
  await confirm()
  assert.equal((await plugin()).version,'1.2.0')
  assert.equal((await plugin()).enabled,false)
  await button('rollback-plugin','file-events')
  await confirm()
  assert.equal((await plugin()).version,'1.1.0')
  assert.equal((await plugin()).enabled,false)
  console.log('PASS disable/recheck, update, rollback, no implicit trust')

  const state=path.join(home,'.rmt-plugin-install')
  const receipt=await read(path.join(state,'file-events.json'))
  assert.match(receipt.revision,/^[a-zA-Z0-9_-]+$/)
  await rename(path.join(state,'backup-'+receipt.revision),path.join(base,'unavailable-backup'))
  assert.equal((await plugin()).previousVersion,null)
  await button('plugin')
  await idle()
  assert.equal(await ui('!!'+q('.update-row[data-plugin=file-events] '+role('updates-rollback-plugin'))),false)
  await choose(v2)
  await confirm()
  assert.equal((await plugin()).version,'1.2.0')
  assert.equal((await plugin()).previousVersion,'1.1.0')
  await button('rollback-plugin','file-events')
  await confirm()
  assert.equal((await plugin()).version,'1.1.0')
  console.log('PASS missing plugin backup allows another update with a fresh rollback point')

  const replacement=path.join(base,'replacement')
  await cp(basic,replacement,{recursive:true})
  const unsigned=await zip(replacement,'99.0.0','bin')
  await choose(unsigned,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/签名/)
  const signed=path.join(base,'basic.rmtplugin')
  sign('plugin',unsigned,key,signed)
  await choose(signed)
  if((await plugin('rmt-basic')).enabled)await confirm()
  await confirm()
  assert.equal((await plugin('rmt-basic')).version,'99.0.0')
  assert.equal((await plugin('rmt-basic')).enabled,false)
  await button('rollback-plugin','rmt-basic')
  await confirm()
  assert.equal((await plugin('rmt-basic')).version,first)
  assert.equal((await plugin('rmt-basic')).enabled,false)
  console.log('PASS unsigned replacement denied, signed bundled plugin updated and restored')

  const source=path.join(base,'ui')
  await cp('ui',source,{recursive:true})
  const index=path.join(source,'index.html'),html=await readFile(index,'utf8')
  async function frontend(version){
    await writeFile(index,html.replace('<html ','<html data-fixture="'+version+'" '))
    const file=path.join(base,version+'.rmtui')
    sign('ui',source,version,'>=0.7.1',key,file)
    return file
  }
  const a=await frontend('100.0.1'),b=await frontend('100.0.2')
  const damaged=path.join(base,'bad.rmtui'),bytes=await readFile(a)
  bytes[100]^=1
  await writeFile(damaged,bytes)
  await button('frontend')
  await choose(damaged,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/签名/)
  await choose(a)
  await confirm()
  assert.ok((await status()).ui.builtin)
  // Make only the isolated chat store unavailable on first launch of the signed UI.
  await app.close()
  app=null
  const chats=path.join(home,'ai','chats'),saved=chats+'.saved'
  await rename(chats,saved)
  await writeFile(chats,'offline fixture',{flag:'wx'})
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  assert.equal((await status()).frontend.installedVersion,'100.0.1')
  assert.equal((await status()).ui.api,2)
  assert.equal(await ui(q('.welcome h1')+'.textContent'),'无法打开对话')
  assert.equal(await ui(q(role('composer'))+'.disabled'),true)
  await wait('!'+q(role('macro-check-tools'))+'.disabled')
  await button('close')
  await rm(chats)
  await rename(saved,chats)
  await click('retry-chat','.suggestions button[title="重新加载"]')
  await wait('!'+q(role('composer'))+'.disabled && !!'+q('.suggestions [data-prompt]'))
  assert.notEqual(await ui(q('.welcome h1')+'.textContent'),'无法打开对话')
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  console.log('PASS unavailable chats do not roll back the signed UI, retry restores the composer')
  assert.equal((await plugin('rmt-basic')).enabled,false)
  await button('frontend')
  await choose(b)
  await confirm()
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.2')
  await button('frontend')
  await button('rollback-ui')
  await confirm()
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  await writeFile(path.join(source,'ai','app.js'),'throw new Error("startup fixture")')
  await button('frontend')
  await choose(await frontend('100.0.3'))
  await confirm()
  await start(45000)
  assert.ok((await status()).ui.builtin)
  assert.match((await status()).ui.warning,/未能按时启动/)
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  console.log('PASS failed startup reloads built-in UI and preserves last healthy release')
  await button('frontend')
  await button('reset-ui')
  await confirm()
  await start()
  assert.ok((await status()).ui.builtin)
  assert.equal(await ui('document.documentElement.dataset.fixture'),undefined)
  console.log('PASS UI signature, activation on restart, upgrade, rollback, restore embedded UI')
}catch(error){
  if(app)console.error(await ui(q('#updates')+'?.innerText.slice(0,700)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-updates-'))
    await rm(base,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
