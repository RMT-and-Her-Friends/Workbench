// Real, isolated Windows update from the bootstrap ZIP to a newer test build.
// No production keys, public repositories, user profile data or input devices.
import {macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync,sign,createHash} from 'node:crypto'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {readFileSync,writeFileSync,mkdirSync,mkdtempSync,cpSync,rmSync,readdirSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {upgradeRange} from '../tools/release-variants.mjs'
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-distribution-'))
const bin=path.join(base,'bin'),home=path.join(base,'profile'),github=path.join(base,'github'),mirror=path.join(base,'mirror')
const before=path.resolve(process.argv[2]||'dist/online-bootstrap'),after=path.resolve(process.argv[3]||'dist/online-beta')
const tar=path.join(process.env.SystemRoot,'System32','tar.exe')
const read=file=>JSON.parse(readFileSync(file))
const put=(file,obj)=>writeFileSync(file,JSON.stringify(obj))
const hash=b=>createHash('sha256').update(b).digest('hex')
const run=(cmd,args,cwd)=>execFileSync(cmd,args,{cwd,windowsHide:true})
const key=path.join(base,'ephemeral.pem')
const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const version=read(path.join(after,'rmt-version.json')).version
function unpack(input,target){
  const meta=read(path.join(input,'rmt-version.json'))
  assert(meta.test)
  mkdirSync(target)
  run(tar,['-xf',path.join(input,'rmt-workbench-'+meta.version+'-windows-x64.zip'),'-C',target])
}
unpack(before,bin)
const original=read(path.join(bin,'rmt-version.json')).version
const exe=path.join(bin,'rmt-workbench.exe')
process.env.RMT_WORKBENCH_EXE=exe
const {launch,until,Cdp,waitTarget,getTargets,reviewShot,setValue,sleep}=await import('./windows.mjs')
const port=9498
let app,mode='',redirects=0,requests=0
function index(scope){return path.join(github,'rmt-'+scope+'-beta','index.json')}
function patch(scope,update){
  const packet=read(index(scope))
  const doc=JSON.parse(packet.payload)
  update(doc.items)
  const payload=JSON.stringify(doc)
  put(index(scope),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})
}
function bump(name,v){
  const item=JSON.parse(read(index('plugins')).payload).items.find(p=>p.name===name)
  const folder=path.join(base,name)
  mkdirSync(folder)
  const raw=readFileSync(path.join(github,item.path))
  const zip=path.join(base,name+'.zip')
  writeFileSync(zip,item.origin==='community'?raw:raw.subarray(11,-64))
  run(tar,['-xf',zip,'-C',folder])
  const doc=path.join(folder,'plugin.json')
  put(doc,{...read(doc),version:v})
  run(tar,['-acf',zip,...readdirSync(folder)],folder)
  const bytes=readFileSync(zip)
  const msg=Buffer.concat([Buffer.from('RMTPLUGIN1\n'),bytes])
  const data=item.origin==='community'?bytes:Buffer.concat([msg,sign(null,msg,privateKey)])
  writeFileSync(path.join(github,item.path),data)
  patch('plugins',list=>Object.assign(list.find(p=>p.name===name),{version:v,size:data.length,sha256:hash(data)}))
}
const server=createServer((req,res)=>{
  requests++
  if(mode==='offline'){req.socket.destroy();return}
  if(mode==='retry'){mode='';res.writeHead(503);res.end();return}
  const url=req.url.split('?')[0]
  if(url.startsWith('/releases/download/')){
    redirects++
    res.writeHead(302,{Location:mode==='unsafe'?'http://localhost:1/blocked':url.replace('/releases/download/','/assets/')+'?token=fixture'})
    res.end()
    return
  }
  const root=url.startsWith('/assets/')?github:mirror
  const file=path.resolve(root,url.split('/').slice(2).join('/'))
  if(!file.startsWith(root+path.sep)||!existsSync(file)){res.writeHead(404);res.end();return}
  const data=readFileSync(file)
  if(mode==='badIndex'||mode==='badPackage')data[Math.floor(data.length/2)]^=1
  res.end(data)
})
const ui=expr=>app.main.eval(expr)
const q=s=>'document.querySelector('+JSON.stringify(s)+')'
const role=n=>'[data-role="'+n+'"]'
const el=n=>q(role(n))
const wait=s=>app.main.wait(s,{timeout:20000})
const rpc=(method,p=null)=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(p)+").catch(e=>({error:e.detail||e.message})))")
const status=()=>rpc('updates.status')
const settings=()=>rpc('updates.settings')
const plugin=async name=>(await status()).plugins.find(p=>p.name===name)
const idle=async(error=false)=>{
  await wait('!'+q('.updates-body')+'.inert')
  assert.equal(await ui(q('.updates-status')+'.dataset.error'),String(error),await ui(q('.updates-status')+'.textContent'))
}
async function click(n,p){
  const selector=p?'.update-row[data-plugin="'+p+'"] '+role('updates-'+n):role(n)
  const node=q(selector)
  await wait(node+'?.getClientRects().length && !'+node+'.disabled && !'+node+'.closest("[inert]")')
  await ui(node+'.click();true')
}
async function action(n,p,error=false){
  await click(p?n:'updates-'+n,p)
  await idle(error)
}
const check=()=>rpc('updates.check',{scope:'workbench'})
async function reconnect(old){
  await until('old WebView released',async()=>old.closed)
  const target=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost'),40000)
  const main=await Cdp.open(target.webSocketDebuggerUrl)
  app={main,close:async()=>{
    await main.eval('window.rmtRequestClose();true').catch(()=>{})
    await until('trial window closed',async()=>main.closed)
  }}
  await wait("document.documentElement.dataset.ready==='true'")
  await sleep(1000)
}
async function confirmRestart(){
  const old=app.main
  await click('updates-confirm')
  await reconnect(old)
}
async function bootstrap(){
  await until('free test port',async()=>!(await getTargets(port)).length)
  app=await launch({home,port})
  await wait('!!'+q('[data-macro-id=hold]'))
}
try{
  writeFileSync(key,privateKey.export({format:'pem',type:'pkcs8'}),{flag:'wx'})
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const baseUrl='http://127.0.0.1:'+server.address().port
  writeFileSync(path.join(bin,'rmt-test-source.txt'),baseUrl+'/releases/download/')
  writeFileSync(path.join(bin,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  for(const [layout,out,channel] of [['github',github,'beta'],['static',mirror,'stable']]){
    run(process.execPath,['tools/distribute.mjs','--input',after,'--out',out,'--key',key,'--layout',layout,'--channel',channel,'--ui','9.0.0','--range',upgradeRange(version,'0.9.1'),'--test'])
  }
  const seed=path.join(base,'seed')
  mkdirSync(path.join(seed,'macros'),{recursive:true})
  put(path.join(seed,'macros','library.json'),{version:1,items:[{kind:'macro',id:'hold',name:'升级保护',parent:null,steps:[
    {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}]}]})
  mkdirSync(path.join(seed,'plugin-data','text-utils'),{recursive:true})
  const memo='plugin-data/text-utils/keep.txt'
  writeFileSync(path.join(seed,memo),'preserve')
  cpSync(seed,home,{recursive:true})
  console.log('Starting isolated version',original)
  await bootstrap()
  assert.equal((await settings()).host,original)
  await click('software')
  await idle()
  await action('check')
  assert.ok(redirects>0)
  await reviewShot(app,'software')
  await setValue(app.main,role('updates-source'),baseUrl+'/mirror/')
  await setValue(app.main,role('updates-channel'),'stable','change')
  await click('updates-auto')
  await action('save')
  await action('check')
  assert.equal((await check())[0].version,version)
  await app.close()
  app=null
  await bootstrap()
  assert.equal((await settings()).settings.source,baseUrl+'/mirror/')
  await click('software')
  await idle()
  await setValue(app.main,role('updates-channel'),'beta','change')
  await action('default')
  assert.equal((await settings()).settings.source,'')
  mode='retry'
  assert.equal((await check())[0].version,version)
  for(const [failure,reason] of [['unsafe',/重定向/],['offline',/网络/],['badIndex',/签名|清单/]]){
    mode=failure
    assert.match((await check()).error,reason)
  }
  mode=''
  await action('check')
  mode='badPackage'
  await action('now',null,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/校验/)
  mode=''
  console.log('PASS stable static source survives restart, reset to beta GitHub layout, redirects, retry, unsafe redirect, offline, bad signatures and corrupt ZIP')
  await action('later')
  assert.equal((await settings()).deferred,true)
  await rpc('updates.settings',{...(await settings()).settings,later:0,autoCheck:true,autoDownload:true})
  await app.close()
  app=null
  await bootstrap()
  await until('verified auto-download',async()=>existsSync(path.join(home,'workbench.download')))
  await sleep(500)
  assert.equal((await settings()).host,original)
  await rpc('updates.settings',{...(await settings()).settings,autoCheck:false,autoDownload:false})
  await click('software')
  await idle()
  console.log('PASS defer, automatic check, downloaded package cached without automatic restart')
  await action('plugin')
  await action('discover')
  await reviewShot(app,'discover')
  for(const name of ['rmt-reader','text-utils']){
    await action('online',name)
    await action('confirm')
    assert.equal((await plugin(name)).enabled,false)
    assert.equal((await plugin(name)).origin,name==='text-utils'?'community':'optional')
    await action('enable',name)
    await action('confirm')
    assert.equal((await plugin(name)).enabled,true)
    if(name==='rmt-reader')await action('discover')
  }
  const originalTextVersion=(await plugin('text-utils')).version
  const catalog=await rpc('tools.catalog')
  assert(catalog.tools.some(t=>t.plugin==='rmt-reader'))
  const tool=catalog.tools.find(t=>t.plugin==='text-utils'&&t.rawName==='text_stats')
  assert(tool)
  const {ticket}=await rpc('views.prepare',{plugin:'text-utils',stamp:(await plugin('text-utils')).stamp,view:'overview',block:0,definition:tool.definition,args:{text:'A\nB\nA'}})
  assert(ticket)
  const result=await rpc('views.run',{ticket})
  assert.match(JSON.stringify(result),/"lines":3/)
  console.log('PASS optional reader and community example installed disabled, trusted, selected and invoked with a one-use tool approval')
  bump('text-utils','1.1.0')
  bump('rmt-reader','1.2.0')
  bump('rmt-basic','1.3.0')
  await action('check')
  await action('available')
  await action('all')
  await wait('!!'+el('updates-impact'))
  await action('confirm')
  for(const [name,ver] of [['text-utils','1.1.0'],['rmt-reader','1.2.0'],['rmt-basic','1.3.0']]){
    assert.equal((await plugin(name)).version,ver)
    assert.equal((await plugin(name)).enabled,false)
  }
  await action('rollback-plugin','text-utils')
  await action('confirm')
  assert.equal((await plugin('text-utils')).version,originalTextVersion)
  await action('check')
  await action('online','text-utils')
  await action('confirm')
  await action('remove','rmt-reader')
  await action('confirm')
  assert.equal(await plugin('rmt-reader'),undefined)
  console.log('PASS impact review, update all, independent bundled update, rollback, single update and uninstall')
  await action('frontend')
  await action('check')
  await action('now')
  await action('confirm')
  assert.equal((await status()).frontend.installedVersion,'9.0.0')
  await click('updates-close')
  await ui(q('[data-macro-id=hold]')+'.click()')
  await click('macro-run')
  await wait(el('macro-status')+'.dataset.state==="running"')
  await click('software')
  await idle()
  await action('check')
  await action('now')
  await action('confirm',null,true)
  assert.match((await rpc('updates.restart',{ticket:'invalid',confirmed:true})).error,/任务/)
  assert.match(await ui(q('.updates-status')+'.textContent'),/任务/)
  assert.equal(await ui(el('macro-status')+'.dataset.state'),'running')
  await click('updates-close')
  await click('macro-stop')
  await wait(el('macro-status')+'.dataset.state==="stopped"')
  console.log('PASS running macro prevented confirmed restart and was not interrupted')
  const library=path.join(home,'macros/library.json')
  const digest=hash(readFileSync(library))
  const oldHash=hash(readFileSync(exe))
  await click('software')
  await idle()
  await action('now')
  await confirmRestart()
  assert.equal((await settings()).host,version)
  assert.equal((await status()).ui.activeVersion,'9.0.0')
  assert.equal((await plugin('rmt-basic')).version,'1.3.0')
  assert.equal((await plugin('text-utils')).version,'1.1.0')
  assert.equal(hash(readFileSync(library)),digest)
  assert.equal(hash(readFileSync(macroFile(home,'library.json'))),digest)
  assert.equal(readFileSync(path.join(home,memo),'utf8'),'preserve')
  assert.equal((await settings()).settings.autoCheck,false)
  assert(readdirSync(bin).filter(n=>n.startsWith('.rmt-update-')).some(n=>{
    const backup=path.join(bin,n,'backup/rmt-workbench.exe')
    return existsSync(backup)&&hash(readFileSync(backup))===oldHash
  }))
  console.log('PASS real '+original+' -> '+version+' restart, backup, independent frontend, bundled receipt, community plugin, macro library and data preserved')
  const good=hash(readFileSync(exe))
  const broken=path.join(base,'broken')
  unpack(after,broken)
  const meta=path.join(broken,'rmt-version.json')
  put(meta,{...read(meta),version:'99.0.0'})
  // A signed package whose executable reports the wrong version must fail startup.
  const failed=path.join(base,'failed.zip')
  run(tar,['-acf',failed,'--options','zip:hdrcharset=UTF-8',...readdirSync(broken,{recursive:true}).filter(f=>statSync(path.join(broken,f)).isFile())],broken)
  const archive=readFileSync(failed)
  patch('workbench',([item])=>{
    writeFileSync(path.join(github,item.path),archive)
    Object.assign(item,{version:'99.0.0',size:archive.length,sha256:hash(archive)})
  })
  await click('software')
  await idle()
  await action('check')
  await action('now')
  await confirmRestart()
  assert.match((await settings()).result,/已恢复.*新版提前退出/)
  assert.equal(hash(readFileSync(exe)),good)
  assert.equal(hash(readFileSync(library)),digest)
  console.log('PASS real failed new process, automatic rollback and old version relaunched, '+requests+' local requests, '+redirects+' redirects')
} catch(e){
  if(app)console.error('UI',await ui(q('#updates')+'?.innerText.slice(0,1200)').catch(()=>''),app?.logs)
  if(existsSync(path.join(bin,'.rmt-update-result')))console.error(readFileSync(path.join(bin,'.rmt-update-result'),'utf8'))
  throw e
} finally{
  await app?.close().catch(()=>{})
  server.close()
  rmSync(key,{force:true})
  if(base.startsWith(os.tmpdir())&&path.basename(base).startsWith('rmt-distribution-'))rmSync(base,{recursive:true,force:true,maxRetries:5,retryDelay:350})
}
