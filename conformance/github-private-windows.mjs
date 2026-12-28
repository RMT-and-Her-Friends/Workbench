// Exercise the EXE downloaded from a private GitHub draft. No fixture server,
// credentials, local source overrides, or simulated releases.
import {spawn,execFileSync} from 'node:child_process'
import {readFileSync,writeFileSync,mkdirSync,mkdtempSync,existsSync,readdirSync,copyFileSync} from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'

const base=path.resolve(process.argv[2])
const zip=path.join(base,'rmt-workbench-0.9.1-windows-x64.zip')
const digest=f=>createHash('sha256').update(readFileSync(f)).digest('hex')
const sums=new Map(readFileSync(path.join(base,'SHA256SUMS.txt'),'utf8').trim().split(/\r?\n/).map(s=>s.split('  ').reverse()))
const root=mkdtempSync(path.join(base,'accept-'))
const app=path.join(root,'workbench'),home=app+'.private-data'
const read=f=>JSON.parse(readFileSync(f,'utf8'))
const tar=path.join(process.env.SystemRoot,'System32/tar.exe')
assert.equal(digest(zip),sums.get(path.basename(zip)))
const contents=execFileSync(tar,['-tf',zip]).toString()
assert.doesNotMatch(contents,/\.pem|\.cmd|trial-server|\.pdb|\.git\/|\.private-data|^\/|\.\.\//im)
mkdirSync(app)
execFileSync(tar,['-xf',zip,'-C',app])
const exe=path.join(app,'rmt-workbench.exe'),old=digest(exe)
const meta=()=>read(path.join(app,'rmt-version.json'))
assert.match(meta().draft,/^v0\.9\.2-private-signed\.\d+$/)
assert.equal(meta().version,'0.9.1')
assert.equal(meta().test,false)
process.env.RMT_WORKBENCH_EXE=exe
process.env.RMT_REVIEW_SHOTS=path.join(root,'screens')
const {Cdp,until,waitTarget,getTargets,sleep,reviewShot}=await import('./windows.mjs')
const port=9486
let main
const rpc=(name,params=null)=>main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(name)+','+JSON.stringify(params)+"))")
const status=()=>rpc('updates.status')
const plugin=async name=>(await status()).plugins.find(p=>p.name===name)
const settings=()=>rpc('updates.settings')
const role=n=>'[data-role="'+n+'"]'
const q=s=>'document.querySelector('+JSON.stringify(s)+')'
const shot=n=>reviewShot({main},n)
async function connect(start=true){
  if(start){
    await until('isolated port available',async()=>!(await getTargets(port)).length)
    const env={...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port}
    delete env.RMT_WORKBENCH_HOME
    delete env.WEBVIEW2_USER_DATA_FOLDER
    const child=spawn(exe,[],{cwd:app,env,stdio:'inherit'})
    child.once('exit',code=>console.log('Workbench exit',code))
  }
  const t=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost'),65000)
  main=await Cdp.open(t.webSocketDebuggerUrl)
  await main.wait('document.documentElement.dataset.ready==="true"',{timeout:60000})
  const config=await settings()
  assert.equal(config.privateDraft,meta().draft)
  assert.equal(config.trust,true)
  assert.equal(config.settings.source,'')
  assert.equal(config.settings.channel,'beta')
  assert.equal(config.host,meta().version)
  assert(existsSync(home))
  console.log('PASS direct EXE, isolated profile, GitHub draft',config.privateDraft,config.host)
}
async function close(){
  if(!main||main.closed)return
  await main.eval('window.rmtRequestClose();true').catch(()=>{})
  await until('window closed',async()=>main.closed,30000)
}
async function click(n,p){
  const el=q(p?'.update-row[data-plugin="'+p+'"] '+role('updates-'+n):role(n))
  await main.wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")',{timeout:35000})
  await main.eval(el+'.click();true')
}
async function action(n,p){
  console.log('UI',n,p||'')
  await click(p?n:'updates-'+n,p)
  await idle()
}
async function idle(){
  await main.wait('!'+q('.updates-body')+'.inert',{timeout:660000})
  assert.notEqual(await main.eval(q('.updates-status')+'.dataset.error'),'true',await main.eval(q('.updates-status')+'.textContent'))
}
try{
  console.log('Isolated run',root)
  await connect()
  const marker=path.join(home,'private-acceptance.txt')
  writeFileSync(marker,'preserved')
  await click('software')
  await idle()
  await action('check')
  await shot('01-update')
  await action('now')
  const cache=path.join(home,'workbench.download')
  const target='rmt-workbench-0.9.2-windows-x64.zip'
  assert.equal(digest(cache),sums.get(target))
  if(!existsSync(path.join(base,target)))copyFileSync(cache,path.join(base,target))
  await shot('02-confirm')
  await click('updates-confirm')
  await until('old instance exited',async()=>main.closed,40000)
  await connect(false)
  await until('health acknowledgement',async()=>readFileSync(path.join(app,'.rmt-update-result'),'utf8').includes('已更新到 0.9.2'),30000)
  assert.equal(meta().version,'0.9.2')
  assert.notEqual(digest(exe),old)
  const job=readdirSync(app).find(n=>n.startsWith('.rmt-update-')&&existsSync(path.join(app,n,'backup')))
  assert.equal(digest(path.join(app,job,'backup','rmt-workbench.exe')),old)
  assert.equal(readFileSync(marker,'utf8'),'preserved')
  console.log('PASS authenticated workbench download hash, upgrade, restart, old EXE backup and data')
  await click('updates')
  await idle()
  await action('discover')
  await shot('03-discover')
  for(const name of ['rmt-reader','text-utils']){
    await action('online',name)
    await action('confirm')
    const p=await plugin(name)
    assert.equal(p.enabled,false)
    assert.equal(p.origin,name==='text-utils'?'community':'optional')
    await action('enable',name)
    await action('confirm')
    assert.equal((await plugin(name)).enabled,true)
    if(name==='rmt-reader')await action('discover')
  }
  const tools=(await rpc('tools.catalog')).tools
  assert(tools.some(t=>t.plugin==='rmt-reader'))
  const tool=tools.find(t=>t.plugin==='text-utils'&&t.rawName==='text_stats')
  assert(tool)
  const {ticket}=await rpc('views.prepare',{plugin:'text-utils',stamp:(await plugin('text-utils')).stamp,view:'overview',block:0,definition:tool.definition,args:{text:'A\nB\nA'}})
  assert(ticket)
  assert.match(JSON.stringify(await rpc('views.run',{ticket})),/"lines":3/)
  console.log('PASS authenticated optional and community plugin installation, explicit trust and one-shot invocation')
  await action('disable','rmt-reader')
  await action('confirm')
  await action('remove','rmt-reader')
  await action('confirm')
  assert.equal(await plugin('rmt-reader'),undefined)
  console.log('PASS disable and uninstall')
  await action('frontend')
  await action('check')
  await action('now')
  await action('confirm')
  assert.equal((await status()).frontend.installedVersion,'0.9.3')
  await click('updates-close')
  await close()
  await sleep(1500)
  await connect()
  assert.equal((await status()).ui.activeVersion,'0.9.3')
  assert.equal((await plugin('text-utils')).enabled,true)
  await click('software')
  await idle()
  await action('check')
  await shot('04-installed')
  assert.match(await main.eval(q('.updates-status')+'.textContent'),/最新版本/)
  console.log('PASS independently signed UI active after restart, retained plugin and latest-version check')
}catch(e){
  if(main&&!main.closed){
    await shot('failure').catch(()=>{})
    console.error(await main.eval(q('.updates-status')+'?.textContent').catch(()=>''))
  }
  throw e
}finally{
  await close()
}
