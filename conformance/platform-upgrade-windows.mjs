// Real, isolated Windows update from the bootstrap ZIP to a newer test build.
// No production keys, public repositories, user profile data or input devices.
import {macroFile} from './plugin-data.mjs'
import {workspaceManagement} from './workspace-management.mjs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync,sign,createHash} from 'node:crypto'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {cpSync,readFileSync,writeFileSync,mkdirSync,mkdtempSync,rmSync,readdirSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
assert.ok(process.argv[2]&&process.argv[3],'用法 npm run test:platform-upgrade:e2e -- <旧测试包目录> <新测试包目录>')
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-distribution-'))
const bin=path.join(base,'bin'),home=path.join(base,'profile'),github=path.join(base,'github'),mirror=path.join(base,'mirror')
const before=path.resolve(process.argv[2]),after=path.resolve(process.argv[3])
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
const {launch,until,Cdp,waitTarget,getTargets,setValue,sleep}=await import('./windows.mjs')
const port=9498
let app,redirects=0,requests=0
function index(scope){return path.join(github,'rmt-'+scope+'-beta','index.json')}
function patch(scope,update){
  const packet=read(index(scope))
  const doc=JSON.parse(packet.payload)
  update(doc.items)
  const payload=JSON.stringify(doc)
  put(index(scope),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})
}
const server=createServer((req,res)=>{
  requests++

  const url=req.url.split('?')[0]
  if(url.startsWith('/releases/download/')){
    redirects++
    res.writeHead(302,{Location:url.replace('/releases/download/','/assets/')+'?token=fixture'})
    res.end()
    return
  }
  const root=url.startsWith('/assets/')?github:mirror
  const file=path.resolve(root,url.split('/').slice(2).join('/'))
  if(!file.startsWith(root+path.sep)||!existsSync(file)){res.writeHead(404);res.end();return}
  const data=readFileSync(file)

  res.end(data)
})
const ui=expr=>app.main.eval(expr)
const q=s=>'document.querySelector('+JSON.stringify(s)+')'
const role=n=>'[data-role="'+n+'"]'

const wait=s=>app.main.wait(s,{timeout:20000})
const rpc=(method,p=null)=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(p)+").catch(e=>({error:e.detail||e.message})))")

const settings=()=>rpc('updates.settings')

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
  const target=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost')&&!t.url.includes('?trial'),80000)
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
// Build two same-name community ZIPs with inert skill text. No plugin code
// is executed. This exercises real indexing, selection and preview over IPC.
async function verifyVariants(){
  const out=path.join(base,'variants')
  const args=['tools/distribute.mjs','--out',out,'--key',key,'--test','--only','plugins']
  for(const [os,arch] of [['linux','arm64'],['windows','x64']]){
    const input=path.join(base,'input-'+os),folder=path.join(input,'plugins')
    mkdirSync(folder,{recursive:true})
    mkdirSync(path.join(input,'skills','demo'),{recursive:true})
    const platform={os,arch,optionalDesktop:['future.desktop']}
    put(path.join(input,'plugin.json'),{$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',
      name:'text-utils',version:'2.0.0',extensions:{'local.rmt.workbench':{requires:{platform,runtime:{node:'>=22'}}}}})
    writeFileSync(path.join(input,'skills/demo/SKILL.md'),'---\nname: demo\ndescription: demo\n---\nfixture')
    run(tar,['-acf',path.join(folder,'text-utils.zip'),'plugin.json','skills/demo/SKILL.md'],input)
    args.push('--input',input)
  }
  run(process.execPath,args)
  for(const name of readdirSync(out))cpSync(path.join(out,name),path.join(github,name),{recursive:true})
  const file=index('plugins'),original=read(file)
  const doc=JSON.parse(original.payload)
  assert.equal(doc.schema,2)
  assert.equal(doc.items.length,2)
  const catalog=async()=>{
    const rows=await rpc('updates.check',{scope:'plugins'})
    assert.equal(rows.length,1,JSON.stringify(rows))
    return rows[0]
  }
  const selected=await catalog()
  assert.equal(selected.problem,null)
  assert.equal(selected.requires.platform.arch,'x64')
  assert.equal(selected.platform.os,'windows')
  assert.deepEqual(selected.platform.missingOptional,['future.desktop'])
  const {ticket}=await rpc('updates.download',selected)
  assert.ok(ticket)
  let preview
  await until('variant preview',async()=>{
    const status=await rpc('updates.progress',{ticket})
    if(status.error)throw Error(status.error)
    preview=status.info
    return status.done
  })
  assert.deepEqual(preview.platform,selected.platform)
  assert.equal(preview.signed,false)
  patch('plugins',items=>{
    const win=items.find(i=>i.requires.platform.os==='windows')
    items.push({...win,path:win.path+'.second'})
  })
  assert.match((await catalog()).problem,/2 个可用/)
  assert.match((await rpc('updates.download',selected)).error,/2 个可用/)
  put(file,original)
  patch('plugins',items=>{for(const p of items)p.requires.runtime.node='>=9999'})
  assert.match((await catalog()).problem,/Node\.js/)
  assert.match((await rpc('updates.download',selected)).error,/Node\.js/)
  put(file,original)
  assert.equal((await catalog()).problem,null)
  console.log('PASS signed multi-target catalog, real Windows x64 ZIP preview, optional desktop, ambiguity and runtime recheck')
}
async function bootstrap(){
  await until('free test port',async()=>!(await getTargets(port)).length)
  app=await launch({home,port})
  if(await ui("!!document.querySelector('iframe[title=rmt-macro]')")){
    await (await app.main.workspace('rmt-macro')).wait('!!'+q('[data-macro-id=hold]'))
    await ui("document.querySelector('.workspace-tabs button').click();true")
  }else await wait('!!'+q('[data-macro-id=hold]'))
}
try{
  writeFileSync(key,privateKey.export({format:'pem',type:'pkcs8'}),{flag:'wx'})
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const baseUrl='http://127.0.0.1:'+server.address().port
  writeFileSync(path.join(bin,'rmt-test-source.txt'),baseUrl+'/releases/download/')
  writeFileSync(path.join(bin,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  for(const [layout,out,channel] of [['github',github,'beta'],['static',mirror,'stable']]){
    run(process.execPath,['tools/distribute.mjs','--input',after,'--out',out,'--key',key,'--layout',layout,'--channel',channel,'--only','workbench','--test'])
  }
  mkdirSync(path.join(home,'macros'),{recursive:true})
  put(path.join(home,'macros/library.json'),{version:1,items:[{kind:'macro',name:'升级保留',id:'hold',parent:null,steps:[{id:'ret',kind:'return',value:1}]}]})
  await bootstrap()
  // Old updaters leave a separately updated service directory in place.
  // Simulate only the receipt that controls that decision.
  const legacy = process.argv.includes('--legacy-service-receipt')
  const source = path.join(bin,'plugins/rmt-macro-service/plugin.json')
  const previousService = read(source).version
  if(legacy){
    mkdirSync(path.join(bin,'.rmt-bundled-install'),{recursive:true})
    put(path.join(bin,'.rmt-bundled-install/rmt-macro-service.json'),{})
  }
  const library=path.join(home,'macros/library.json')
  const digest=hash(readFileSync(library)),oldHash=hash(readFileSync(exe))
  assert.equal((await settings()).host,original)
  await click('software')
  await idle()
  await setValue(app.main,role('updates-channel'),'beta','change')
  await action('default')
  await action('save')
  await action('check')
  assert.equal((await check())[0].version,version)
  await action('now')
  await confirmRestart()
  assert.equal((await settings()).host,version)
  const shell=path.join(bin,'plugins/rmt-workbench-ui.zip')
  const shellVersion=read('packs/workbench/plugin.json').version
  const standalone=path.join(after,'plugins','rmt-workbench-ui-'+shellVersion+'-windows-x64.zip')
  const expectedShell=hash(readFileSync(standalone))
  assert.equal(hash(readFileSync(shell)),expectedShell)
  assert.equal(read(path.join(bin,'rmt-version.json')).workbenchZip,undefined)
  assert.equal((await rpc('updates.status')).frontend.builtinVersion,shellVersion)
  const pending=(await rpc('tools.catalog')).plugins
  for(const name of ['rmt-chat','rmt-macro','rmt-island','rmt-task-center','rmt-ai-service','rmt-macro-service']){
    const plugin=pending.find(p=>p.name===name)
    assert.equal(plugin?.enabled,false,name+' unexpectedly activated')
    assert.equal(plugin.pendingReview,'proposed',name)
  }
  assert.deepEqual(await rpc('services.list'),[])
  assert.equal(hash(readFileSync(library)),digest)
  await app.close()
  await until('free test port',async()=>!(await getTargets(port)).length)
  app=await launch({home,port})
  assert.deepEqual(app.startupReviews,[])
  await workspaceManagement(app).reviewPending()
  assert.equal(app.startupReviews.length,1)
  assert.equal(app.startupReviews[0].approved,true)
  console.log('PASS updater installed files without executing them, user approved exact new revisions separately')
  if(await ui("!!document.querySelector('iframe[title=rmt-macro]')")){
    await (await app.main.workspace('rmt-macro')).wait('!!'+q('[data-macro-id=hold]'))
    await ui("document.querySelector('.workspace-tabs button').click();true")
  }else await wait('!!'+q('[data-macro-id=hold]'))
  assert.equal(hash(readFileSync(library)),digest)
  assert.equal(hash(readFileSync(macroFile(home,'library.json'))),digest)
  const active=(await rpc('tools.catalog')).plugins.filter(p=>p.enabled)
  for(const name of ['rmt-chat','rmt-macro','rmt-island','rmt-task-center','rmt-ai-service','rmt-macro-service']){
    const plugin=active.find(p=>p.name===name)
    assert.ok(plugin,name+' not enabled')
    assert.equal(plugin.version,read(path.join('packs',name.slice(4),'plugin.json')).version,name)
  }
  if(legacy){
    assert.equal(read(source).version,previousService)
    assert.equal(read(path.join(home,'plugins/rmt-macro-service/plugin.json')).version,read('packs/macro-service/plugin.json').version)
    console.log('PASS legacy updater skipped old service directory, verified staged service migrated')
  }
  assert(readdirSync(bin).filter(n=>n.startsWith('.rmt-update-')).some(n=>{
    const backup=path.join(bin,n,'backup/rmt-workbench.exe')
    return existsSync(backup)&&hash(readFileSync(backup))===oldHash
  }))
  console.log('PASS signed test update '+original+' -> '+version+', original library, plugin activation and executable backup')
  await verifyVariants()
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
  assert.equal(hash(readFileSync(shell)),expectedShell)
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
