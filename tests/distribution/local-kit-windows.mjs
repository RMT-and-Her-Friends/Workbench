import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {execFileSync,spawn} from 'node:child_process'
import {existsSync,mkdtempSync,readFileSync,readdirSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
const zip=path.resolve(process.argv[2])
const hash=f=>createHash('sha256').update(readFileSync(f)).digest('hex')
assert.equal(hash(zip),readFileSync(zip+'.sha256','utf8').split(' ')[0])
const root=mkdtempSync(path.join(os.tmpdir(),'local-'))
const app=path.join(root,'若梦兔工作台'),data=app+'.data'
execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-Command',
  '[IO.Compression.ZipFile]::ExtractToDirectory($env:RMT_KIT_HOST,$env:RMT_KIT_OUT)'],
  {env:{...process.env,RMT_KIT_HOST:zip,RMT_KIT_OUT:app},windowsHide:true})
const meta=JSON.parse(readFileSync(path.join(app,'rmt-version.json')))
assert(meta.local&&!meta.draft&&!meta.test)
const exe=path.join(app,'rmt-workbench.exe')
process.env.RMT_WORKBENCH_EXE=exe
const {Cdp,until,getTargets,waitTarget,sleep}=await import('../helpers/windows.mjs')
const port=9491
let main,child
const rpc=name=>main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(name)+"))")
const plugins=async()=>(await rpc('updates.status')).plugins
async function open(){
  await until('unused port',async()=>!(await getTargets(port)).length)
  const env={...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port}
  delete env.RMT_WORKBENCH_HOME
  delete env.WEBVIEW2_USER_DATA_FOLDER
  child=spawn(exe,[],{cwd:app,env,stdio:'inherit'})
  const target=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost'),40000)
  main=await Cdp.open(target.webSocketDebuggerUrl)
  await main.wait('document.documentElement.dataset.ready==="true"')
  const config=await rpc('updates.settings')
  assert.equal(config.host,meta.version)
  assert(config.localPackage&&!config.privateDraft&&!config.settings.autoCheck&&!config.settings.autoDownload)
  assert(existsSync(data))
}
async function close(){
  if(!child||child.exitCode!==null)return
  if(main&&!main.closed)await main.eval('window.rmtRequestClose();true').catch(()=>{})
  await until('application exit',async()=>child.exitCode!==null,20000).catch(()=>child.kill())
  assert.equal(child.exitCode,0)
}
async function idle(){
  await main.wait('!document.querySelector(".updates-body").inert',{timeout:60000})
  assert.notEqual(await main.eval('document.querySelector(".updates-status").dataset.error'),'true',
    await main.eval('document.querySelector(".updates-status").textContent'))
}
async function click(name){
  const q='document.querySelector("[data-role='+name+']")'
  await main.wait(q+'?.getClientRects().length&&!'+q+'.disabled&&!'+q+'.closest("[inert]")')
  await main.eval(q+'.click();true')
  await idle()
}
try{
  await open()
  const initial=await plugins()
  assert.equal(initial.filter(p=>p.bundled).length,12)
  console.log('PASS clean EXE start, 12 bundled plugins, sibling data, no automatic update check')
  await click('updates')
  const extras=path.join(app,'plugins')
  const files=readdirSync(extras).filter(name=>/-windows-x64\.(zip|rmtplugin)$/.test(name))
  assert.equal(files.length,4)
  assert(!initial.some(p=>files.some(f=>f.startsWith(p.name+'-'))),
    'Storing a standalone archive beside bundled plugins must not install it')
  assert.equal(files.filter(f=>f.endsWith('.rmtplugin')).length,existsSync(zip+'.sig')?3:0)
  for(const f of files){
    const file=path.join(extras,f)
    assert(readFileSync(path.join(app,'rmt-portable.txt'),'utf8').includes(hash(file)))
    const {result:{root}}=await main.send('DOM.getDocument')
    const {result:{nodeId}}=await main.send('DOM.querySelector',{nodeId:root.nodeId,selector:'[data-role=updates-file]'})
    const reply=await main.send('DOM.setFileInputFiles',{nodeId,files:[file]})
    assert(!reply.error)
    await idle()
    await main.wait('document.querySelector("[data-role=updates-confirm]")')
    const signed=f.endsWith('.rmtplugin')
    assert.match(await main.eval('document.querySelector(".updates-body").textContent'),signed?/已通过发布签名验证/:/未签名/)
    await click('updates-confirm')
    const plugin=(await plugins()).find(p=>f.startsWith(p.name+'-'+p.version+'-'))
    assert(plugin&&!plugin.enabled&&!plugin.bundled)
    assert.equal(plugin.origin,signed?'optional':'local')
    console.log('PASS local install, disabled by default',plugin.name,plugin.version)
  }
  await click('updates-close')
  await close()
  await sleep(500)
  await open()
  assert.equal((await plugins()).filter(p=>!p.bundled&&!p.enabled).length,4)
  console.log('PASS restart and four retained local packages',root)
}finally{
  await close()
}
