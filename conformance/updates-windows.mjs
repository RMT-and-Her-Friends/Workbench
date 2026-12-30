import {aiFile,macroFile} from './plugin-data.mjs'
import {packageUI} from '../tools/stage-plugins.mjs'
// No production signing keys, user profile or live install. Exercise the real
// WebView2 file control and ship a distinct index to catch mixed asset sources.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync,createHash,sign as signFixture} from 'node:crypto'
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
async function click(name,selector=role(name),page=app.main){
  const e=q(selector)
  await page.wait(e+'?.getClientRects().length && !'+e+'.disabled && !'+e+'.closest("[inert]")')
  await page.eval(e+'.click();true')
}
async function openUpdates(page=app.main){
  await click('updates',undefined,page)
  // Workspace buttons ask the parent shell to present the package manager.
  await wait(q('#updates')+'.open')
  await idle()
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
  // Workspace impact checks finish asynchronously before the install starts.
  await wait('!'+q(role('updates-confirm'))+' || '+q('.updates-status')+'.dataset.error==="true"')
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
  if(await ui('document.body.classList.contains("workspace-active")'))
    await click('workbench','.workspace-tabs button:first-child')
  await openUpdates()
}

async function community(){
  const fixture=path.join(base,'example')
  await cp('packs/examples/file-events',fixture,{recursive:true})
  const v1=await zip(fixture,'1.1.0','server.mjs')
  const server=path.join(fixture,'server.mjs')
  const src=await readFile(server,'utf8')
  assert.match(src,/maximum:48/)
  await writeFile(server,src.replace('maximum:48','maximum:47'))
  const v2=await zip(fixture,'1.2.0','server.mjs')
  await choose(v1)
  await confirm()
  assert.equal((await plugin()).enabled,false)
  await button('enable','file-events')
  await confirm()
  assert.equal((await plugin()).enabled,true)
  const guides=()=>ui('[...document.querySelectorAll(".plugin-guide[data-plugin=file-events] strong")].map(el=>el.textContent).sort()')
  assert.deepEqual(await guides(),['文件标签','监听文件变化'].sort())
  await button('close')
  let editor=await app.main.workspace('rmt-macro')
  const macro=(name,selector)=>click(name,selector,editor)
  await macro('macro-new')
  await macro('macro-add')
  await macro('label','[data-macro-tool$="file_label"]')
  await editor.wait('!!'+q('[data-editor=slider]')+' && !!'+q('[data-editor=color]'))
  assert.deepEqual(await editor.eval('[...document.querySelectorAll(".mf-section")].map(el=>el.textContent)'),['标签内容','外观'])
  const values=()=>editor.eval('["size","color"].map(k=>document.querySelector("[data-param="+k+"]").value)')
  const old=await values()
  await macro('macro-preset')
  assert.deepEqual(await values(),['24','#c85036'])
  await macro('macro-undo')
  assert.deepEqual(await values(),old)
  console.log('PASS ZIP install, explicit trust, plugin form controls, grouped fields, one-step preset undo')
  await editor.wait(q(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=null
  const library=macroFile(home,'library.json')
  const book=await read(library)
  const callee=book.items.find(m=>m.steps?.some(s=>s.rawName==='file_label'))
  callee.name='生成文件标签'
  callee.steps[0].args.file=path.join(home,'sample.txt')
  const definition=callee.steps[0].definition
  assert.ok(definition)
  book.items.push({kind:'macro',id:'scheduled',name:'每日归档',parent:null,
    triggers:[{id:'daily',kind:'interval',seconds:86400,enabled:true}],steps:[
      {kind:'variable',id:'hold',name:'放行',scope:'shared',op:'wait',value:true,timeoutMs:120000},
      {kind:'call',id:'use',macroId:callee.id,args:{}}]})
  await writeFile(library,JSON.stringify(book))
  await start()
  await button('close')
  editor=await app.main.workspace('rmt-macro')
  await macro('security')
  const scheduled='.security [data-macro-id=scheduled]'
  await editor.wait('!!'+q(scheduled))
  if(await editor.eval('!!'+q(scheduled+' '+role('permission-trust'))))
    await macro('authorize schedule',scheduled+' '+role('permission-trust'))
  await editor.wait(q(scheduled)+'.innerText.includes("已信任")')
  await macro('security-done')
  await macro('scheduled','[data-macro-id=scheduled]')
  await macro('macro-run')
  await editor.wait(q(role('macro-status'))+'.dataset.state==="running"')
  await openUpdates(editor)
  await button('disable','file-events')
  const impact=()=>wait(q(role('updates-impact'))+'?.innerText')
  assert.match(await impact(),/1 个进行中任务/)
  const {reviewShot}=await import('./windows.mjs')
  await reviewShot(app,'16-impact')
  assert.match(await impact(),/每日归档/)
  await button('back')
  await button('close')
  // Opening the manager selects the shell. Return to the same running macro.
  await click('macro','button[data-workspace=rmt-macro]')
  await macro('macro-stop')
  await editor.wait(q(role('macro-status'))+'.dataset.state==="stopped"')
  await openUpdates(editor)
  await choose(v2)
  assert.match(await impact(),/生成文件标签/)
  assert.match(await impact(),/每日归档/)
  assert.match(await impact(),/每 86400 秒 · 已启用/)
  assert.match(await impact(),/0 个进行中任务/)
  await confirm()
  assert.equal((await plugin()).enabled,false)
  assert.deepEqual(await guides(),[])
  assert.equal((await plugin()).version,'1.2.0')
  assert.equal((await plugin()).enabled,false)
  await button('enable','file-events')
  await confirm()
  const report=await wait(q(role('updates-report'))+'?.innerText')
  assert.match(report,/生成文件标签.*步骤 1.*file_label.*需核对定义/)
  await reviewShot(app,'16-check')
  await button('review')
  await editor.wait('!!document.querySelector("#macro-pop[open] [data-role=macro-tool-review]")')
  await macro('review close','#macro-pop .dialog-title button')
  const savedBook=await read(library)
  assert.equal(savedBook.items.find(m=>m.id===callee.id).steps[0].definition,definition)
  assert.equal(savedBook.items.find(m=>m.id==='scheduled').triggers[0].enabled,true)
  await openUpdates(editor)
  await button('disable','file-events')
  await confirm()
  console.log('PASS active caller, enabled schedule and plugin references shown before disable, changed definition requires review after update')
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

}

async function signedUpdates(){
  await mkdir(bin)
  process.env.RMT_WORKBENCH_EXE=path.join(bin,'rmt-workbench.exe')
  await copyFile(original,process.env.RMT_WORKBENCH_EXE)
  const basic=path.join(bin,'plugins','rmt-basic')
  await cp(path.join(path.dirname(original),'plugins','rmt-basic'),basic,{recursive:true})
  for(const name of ['rmt-workbench-ui.zip','rmt-macro-service','rmt-ai-service','rmt-chat.zip','rmt-macro.zip']){
    await cp(path.join(path.dirname(original),'plugins',name),path.join(bin,'plugins',name),{recursive:true})
  }
  const first=(await read(path.join(basic,'plugin.json'))).version
  const {privateKey}=generateKeyPairSync('ed25519')
  await writeFile(key,privateKey.export({format:'pem',type:'pkcs8'}),{mode:0o600})
  await writeFile(path.join(bin,process.env.RMT_TEST_DISTRIBUTION?'rmt-test.pub':'rmt-release.pub'),sign('public',key))
  await start()
  const expected=(await read('packs/workbench/plugin.json')).version
  const initial=await status()
  assert.equal(initial.frontend.builtinVersion,expected)
  assert.equal(initial.ui.activeVersion,expected)
  console.log('PASS running workbench matches plugin.json '+expected)
  const prefs=path.join(home,'plugins.enabled.json')
  assert.equal((await plugin('rmt-basic')).enabled,true)
  await button('disable','rmt-basic')
  await wait('!!'+q('.update-row[data-plugin=rmt-basic] '+role('updates-enable')))
  await idle()
  await app.close()
  app=null
  const savedPrefs=await readFile(prefs)
  await writeFile(prefs,'{')
  await start()
  assert.equal((await plugin('rmt-basic')).enabled,false)
  assert.equal(await readFile(prefs,'utf8'),'{')
  assert.match(await ui(q('[data-role=plugins]')+'.textContent'),/plugins\.enabled\.json/)
  await app.close()
  app=null
  await writeFile(prefs,savedPrefs)
  await start()
  await button('enable','rmt-basic')
  await wait('!!'+q('.update-row[data-plugin=rmt-basic] '+role('updates-disable')))
  await idle()
  assert.equal((await plugin('rmt-basic')).enabled,true)
  console.log('PASS corrupted settings keep bundled plugins off and preserve the damaged file')
  assert.ok(await ui(`(()=>{
    const nav=document.querySelector('.nav-bottom')
    nav.style.width='198px'
    const fits=[nav,...nav.querySelectorAll('button')].every(el=>el.scrollWidth<=el.clientWidth+1)
    nav.style.removeProperty('width')
    return fits
  })()`),'buttons fit the narrowest navigation rail')
  await community()
  const replacement=path.join(base,'replacement')
  await cp(basic,replacement,{recursive:true})
  const unsigned=await zip(replacement,'99.0.0','bin')
  await choose(unsigned,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/签名/)
  const signed=path.join(base,'basic.rmtplugin')
  sign('plugin',unsigned,key,signed)
  await choose(signed)
  await confirm()
  assert.equal((await plugin('rmt-basic')).version,'99.0.0')
  assert.equal((await plugin('rmt-basic')).enabled,false)
  await button('rollback-plugin','rmt-basic')
  await confirm()
  assert.equal((await plugin('rmt-basic')).version,first)
  assert.equal((await plugin('rmt-basic')).enabled,false)
  console.log('PASS unsigned replacement denied, signed bundled plugin updated and restored')

  const source=path.join(base,'ui')
  await cp('packs/workbench',source,{recursive:true})
  const index=path.join(source,'index.html'),html=await readFile(index,'utf8')
  async function frontend(version){
    await writeFile(index,html.replace('<html ','<html data-fixture="'+version+'" '))
    const file=path.join(base,version+'.rmtplugin')
    const manifest=path.join(source,'plugin.json')
    await writeFile(manifest,JSON.stringify({...await read(manifest),version}))
    sign('plugin',path.join(base,packageUI(source,base)),key,file)
    return file
  }
  const a=await frontend('100.0.1'),b=await frontend('100.0.2')
  // A previously installed, validly signed API 2 package may declare a
  // broad host range. Reject it before its entry point can open old storage.
  const legacyVersion='100.0.0'
  const manifest={version:legacyVersion,api:2,host:'>=0.8.0',files:[
    {path:'index.html',text:'<html data-fixture="legacy"><script src="./old.js"></script></html>'},
    {path:'old.js',text:'document.title="Old interface"'},
  ]}
  const message=Buffer.from('RMTUI1\n'+JSON.stringify(manifest))
  const legacy=Buffer.concat([message,signFixture(null,message,privateKey)])
  const sha256=createHash('sha256').update(legacy).digest('hex')
  const legacyPath=path.join(base,'api2.rmtui')
  await writeFile(legacyPath,legacy,{flag:'wx'})
  await button('frontend')
  await choose(legacyPath,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/不兼容/)
  await app.close()
  app=null
  const install=path.join(home,'frontend')
  await mkdir(install,{recursive:true})
  await writeFile(path.join(install,sha256+'.rmtui'),legacy,{flag:'wx'})
  await writeFile(path.join(install,'state.json'),JSON.stringify({
    installed:{version:legacyVersion,sha256},previous:null,phase:'Ready'
  }))
  await start()
  const recovered=await status()
  assert.ok(recovered.ui.builtin)
  assert.match(recovered.ui.warning,/不兼容/)
  assert.equal(recovered.frontend.installedVersion,null)
  assert.equal(await ui('document.documentElement.dataset.fixture'),undefined)
  console.log('PASS API 2 package rejected during preview and previously installed copy falls back to default workbench')
  const damaged=path.join(base,'bad.rmtplugin'),bytes=await readFile(a)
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
  const chats=aiFile(home,'chats'),saved=chats+'.saved'
  await rename(chats,saved)
  await writeFile(chats,'offline fixture',{flag:'wx'})
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  assert.equal((await status()).frontend.installedVersion,'100.0.1')
  assert.equal((await status()).ui.api,3)
  await button('close')
  const editor=await app.main.workspace('rmt-macro')
  await editor.wait('!'+q(role('macro-check-tools'))+'.disabled')
  const chat=await app.main.workspace('rmt-chat')
  await chat.wait(q('.welcome h1')+'.textContent==="无法打开对话"')
  assert.equal(await chat.eval(q(role('composer'))+'.disabled'),true)
  await rm(chats)
  await rename(saved,chats)
  await click('retry-chat','.suggestions button[title="重新加载"]',chat)
  await chat.wait('!'+q(role('composer'))+'.disabled && !!'+q('.suggestions [data-prompt]'))
  assert.notEqual(await chat.eval(q('.welcome h1')+'.textContent'),'无法打开对话')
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
  await writeFile(path.join(source,'shell.js'),'throw new Error("startup fixture")')
  await button('frontend')
  await choose(await frontend('100.0.3'))
  await confirm()
  await app.close()
  app=await (await import('./windows.mjs')).launch({home,port,readyTimeout:45000,recovery:true})
  assert.ok((await status()).ui.recovery)
  assert.match((await status()).ui.warning,/启动超时/)
  await start()
  assert.equal(await ui('document.documentElement.dataset.fixture'),'100.0.1')
  console.log('PASS failed startup opens recovery and preserves last healthy release')
  await button('frontend')
  await button('reset-ui')
  await confirm()
  await start()
  assert.ok((await status()).ui.builtin)
  assert.equal(await ui('document.documentElement.dataset.fixture'),undefined)
  console.log('PASS UI signature, activation on restart, upgrade, rollback, restore default workbench')
}

try{
  if(process.argv.includes('--community-only')){
    // Community packages live under the disposable profile. Never install
    // bundled replacements or test keys beside the supplied production exe.
    await start()
    await community()
  }else await signedUpdates()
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
