// Only isolated, non-input desktop and disposable distribution-test builds.
// No interaction with a production instance, account, transport or model.
import assert from 'node:assert/strict'
import {spawn,execFileSync} from 'node:child_process'
import {createHash,randomUUID,generateKeyPairSync,sign} from 'node:crypto'
import {once} from 'node:events'
import {copyFileSync,renameSync,readFileSync,writeFileSync,mkdirSync,mkdtempSync,rmSync,readdirSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {upgradeRange} from '../tools/release-variants.mjs'
import {macroFile,aiFile} from './plugin-data.mjs'
import {workspaceManagement} from './workspace-management.mjs'
assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-upgrade-recovery-'))
const home=path.join(base,'profile')
const tar=path.join(process.env.SystemRoot,'System32','tar.exe')
const read=file=>JSON.parse(readFileSync(file))
function put(file,obj){
  mkdirSync(path.dirname(file),{recursive:true})
  writeFileSync(file,JSON.stringify(obj))
}
const hash=b=>createHash('sha256').update(b).digest('hex')
const digest=file=>hash(readFileSync(file))
function unpack(input,name){
  const root=path.join(base,name)
  const {version,test}=read(path.join(input,'rmt-version.json'))
  assert.equal(test,true)
  mkdirSync(root)
  const zip=path.join(input,'rmt-workbench-'+version+'-windows-x64.zip')
  execFileSync(tar,['-xf',zip,'-C',root],{windowsHide:true})
  const exe=path.join(root,'rmt-workbench.exe')
  assert.ok(readFileSync(exe).includes('RMT-DISTRIBUTION-TEST-V1'))
  console.log('Test archive',version,digest(zip))
  return {root,exe,version,zip}
}
const previous=unpack(process.argv[2],'previous')
const candidate=unpack(process.argv[3],'candidate')
process.env.RMT_WORKBENCH_EXE=candidate.exe
const {until,Cdp,waitTarget,getTargets,sleep,setValue,launch}=await import('./windows.mjs')
const port=9523
const env={...process.env,RMT_WORKBENCH_HOME:home,
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port+' --mute-audio'}
for(const name of Object.keys(env))if(/^(RMT_AI_|RMT_SERVICE_INPUT_|RMT_INPUT_|WEBVIEW2_USER_DATA_FOLDER$)/i.test(name))delete env[name]
function run(exe,args=[],extra={},cwd=path.dirname(exe)){
  const child=spawn(exe,args,{cwd,env:{...env,...extra},stdio:['ignore','pipe','pipe'],windowsHide:true})
  child.stdout.resume()
  child.stderr.on('data',data=>console.error(data.toString().slice(0,400)))
  child.exit=once(child,'exit')
  return child
}
const free=()=>until('free test port',async()=>!(await getTargets(port)).length)
async function connect(){
  const target=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost')&&!t.url.includes('?trial'),40000)
  const main=await Cdp.open(target.webSocketDebuggerUrl)
  await main.wait("document.documentElement.dataset.ready==='true'",{timeout:30000})
  return main
}
const rpc=(main,method,params=null)=>main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+"))")
let firstOpen=true
const draft='升级测试未发送草稿'
const draftRow="[...document.querySelectorAll('[data-role=draft-item]')].find(el=>el.title.includes('"+draft+"'))"
const originalDraft=main=>main.eval("Object.entries(localStorage).filter(([k,v])=>k.includes('ai.drafts.v1.')&&v.includes('"+draft+"'))")
let browserDraft
async function check(main,app,expectDraft=true){
  assert.equal((await rpc(main,'updates.settings')).host,app.version)
  const names=['rmt-macro','rmt-macro-service','rmt-chat','rmt-ai-service']
  const catalog=await rpc(main,'tools.catalog')
  console.log('Profile view',app.version,catalog.plugins.filter(p=>names.includes(p.name)).map(p=>[p.name,p.version,p.enabled]))
  for(const name of names)assert.ok(catalog.plugins.find(p=>p.name===name)?.enabled,name+' unavailable')
  const macro=await main.workspace('rmt-macro')
  await macro.wait("!!document.querySelector('[data-macro-id=hold]')")
  const chat=await main.workspace('rmt-chat')
  await chat.wait("document.querySelector('[data-role=composer]')?.disabled===false")
  if(firstOpen){
    firstOpen=false
    await setValue(chat,'[data-role=composer]',draft)
    await chat.eval("document.querySelector('[data-role=new-chat]').click();true")
  }
  if(expectDraft){
    await chat.wait('!!'+draftRow)
    await chat.eval(draftRow+'.click();true')
    await chat.wait("document.querySelector('[data-role=composer]').value==='"+draft+"'")
  }else {
    assert.equal(await chat.eval('!!'+draftRow),false)
    assert.equal(await chat.eval("document.querySelector('[data-role=composer]').value"),'')
    assert.deepEqual(await originalDraft(main),browserDraft)
  }

  await chat.wait("[...document.querySelectorAll('.chat-item')].some(el=>el.textContent.includes('升级会话'))")
  await chat.eval("[...document.querySelectorAll('.chat-item')].find(el=>el.textContent.includes('升级会话')).click();true")
  await chat.wait("document.body.innerText.includes('保留回答')")
  console.log('PASS macro library and conversation reopened, draft',expectDraft?'visible':'held for consent',app.version)
}
async function inspect(app){
  await free()
  const child=run(app.exe)
  let main
  try{
    main=await connect()
    await check(main,app)
    if(app===previous)browserDraft=await originalDraft(main)
  }finally{
    await main?.eval('window.rmtRequestClose();true').catch(()=>{})
    await Promise.race([child.exit,sleep(5000)])
    if(child.exitCode===null)child.kill()
    await child.exit
    main?.close()
  }
}
const profile=file=>path.join(home,file)
const chatId=randomUUID()
const chatFile='ai/chats/'+chatId+'.json'
const library='macros/library.json'
const prefs='plugins.enabled.json'
function snapshot(){
  const map={}
  for(const rel of [library,chatFile,prefs,'keep','plugins.permissions.json','drafts','plugins','.rmt-plugin-install']){
    const files=statSync(profile(rel)).isDirectory()?readdirSync(profile(rel),{recursive:true}).map(p=>path.join(rel,p)):[rel]
    for(const f of files)if(statSync(profile(f)).isFile())map[f]=digest(profile(f))
  }
  console.log('Profile snapshot',Object.keys(map).length,hash(JSON.stringify(map)),map[prefs])
  return map
}
try{
  put(profile(library),{version:1,items:[{kind:'macro',name:'升级保留',id:'hold',parent:null,steps:[{id:'ret',kind:'return',value:1}]}]})
  put(profile(chatFile),{id:chatId,title:'升级会话',created:1,updated:2,messages:[
    {role:'user',content:'问题'},{role:'assistant',content:'保留回答',model:'fixture',status:'done'}
  ]})
  put(profile('keep'),{untouched:true})
  put(profile('plugins.permissions.json'),{sample:{stamp:'v1',default:'prompt',tools:{}}})
  put(profile('drafts/keep.json'),{text:'保留编辑'})
  await inspect(previous)
  // Non-managed trees, a local edit and an independently delivered package
  // must remain untouched even on a successful upgrade.
  put(profile('plugins/local-sample/plugin.json'),{name:'local-sample',version:'2.0.0',displayName:'用户插件'})
  put(profile('plugins/rmt-task-center/keep.json'),{local:true})
  const receipt=profile('.rmt-plugin-install/rmt-island.json')
  put(receipt,{...read(receipt),source:'optional'})
  put(profile('.rmt-plugin-install/removed-sample.removed'),1)
  put(profile(prefs),{...read(profile(prefs)),'rmt-island':'off','rmt-task-center':'off','removed-sample':'off'})
  const before=snapshot()
  const oldExe=digest(previous.exe)
  const {privateKey,publicKey}=generateKeyPairSync('ed25519')
  writeFileSync(path.join(previous.root,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  const result=path.join(previous.root,'.rmt-update-result')
  function prepare(){
    const token=randomUUID().replaceAll('-','')
    const job=path.join(previous.root,'.rmt-update-'+token)
    mkdirSync(job)
    for(const f of ['rmt-updater.exe','vcruntime140.dll','vcruntime140_1.dll'])
      copyFileSync(path.join(previous.root,f),path.join(job,f))
    writeFileSync(path.join(job,'lease'),'')
    copyFileSync(candidate.zip,path.join(job,'package.zip'))
    const payload=JSON.stringify({schema:1,test:true,channel:'beta',scope:'workbench',platform:'windows-x64',items:[{
      kind:'workbench',name:'rmt-workbench',version:candidate.version,displayName:'RMT',origin:'official',
      requires:{host:upgradeRange(candidate.version)},path:'workbench/fixture.zip',notes:'',size:statSync(candidate.zip).size,sha256:digest(candidate.zip)
    }]})
    put(path.join(job,'index.json'),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})
    return job
  }
  // Recovery runs outside the installation. Check every original file
  // after both passes, including the updater and the optional components.
  const reference=new Map(readdirSync(previous.root,{recursive:true}).filter(name=>statSync(path.join(previous.root,name)).isFile())
    .map(name=>[name,digest(path.join(previous.root,name))]))
  const modern=readFileSync(path.join(previous.root,'rmt-updater.exe')).includes('RMT-ARCHITECTURE-REVIEW-V1')
  const recover=async(job,legacy=false,expectConflict=false)=>{
    const updater=run(path.join(candidate.root,'rmt-updater.exe'),['--recover',...(legacy?[previous.zip]:[])],{},job)
    await until('recover exit',()=>updater.exitCode!==null,60000)
    const message=readFileSync(path.join(job,'recovery-result.txt'),'utf8')
    if(expectConflict){
      assert.notEqual(updater.exitCode,0)
      assert.match(message,/外部改动/)
      return
    }
    assert.equal(updater.exitCode,0,message)
    for(const [name,hash] of reference)assert.equal(digest(path.join(previous.root,name)),hash,name)
    assert.equal(existsSync(path.join(previous.root,'.rmt-upgrade')),false)
    assert.deepEqual(snapshot(),before)
  }
  for(const point of ['old-moved','new-installed','undo']){
    const job=prepare()
    if(modern){
      const updater=run(path.join(job,'rmt-updater.exe'),['beta'],{RMT_TEST_UPDATER_EXIT:point,RMT_TEST_TRIAL_EXIT:'before-handshake'})
      await until('updater interrupted',()=>updater.exitCode!==null,90000)
      assert.equal(updater.exitCode,78,existsSync(result)&&readFileSync(result,'utf8'))
      assert.ok(existsSync(path.join(job,'moves.json')))
    }else{
      // The real legacy binary cannot be instrumented. Recreate its exact
      // filesystem states from the two test archives, with no move journal.
      const stage=path.join(job,'stage'),backup=path.join(job,'backup')
      mkdirSync(stage);mkdirSync(backup)
      execFileSync(tar,['-xf',candidate.zip,'-C',stage],{windowsHide:true})
      for(const name of ['README.md','rmt-version.json','rmt-workbench.exe']){
        const target=path.join(previous.root,name)
        renameSync(target,path.join(backup,name))
        if(name==='rmt-workbench.exe'&&point==='old-moved')break
        renameSync(path.join(stage,name),target)
      }
      if(point==='undo'){
        const file='rmt-version.json'
        renameSync(path.join(previous.root,file),path.join(stage,file))
        renameSync(path.join(backup,file),path.join(previous.root,file))
        renameSync(previous.exe,path.join(stage,'rmt-workbench.exe'))
      }
    }
    assert.equal(existsSync(previous.exe),point==='new-installed')
    if(point==='new-installed'){
      const changed=path.join(previous.root,'README.md')
      const saved=readFileSync(changed)
      writeFileSync(changed,'user modification')
      await recover(job,!modern,true)
      assert.equal(readFileSync(changed,'utf8'),'user modification')
      writeFileSync(changed,saved)
    }
    await recover(job,!modern)
    await recover(job)
    console.log('PASS',modern?'updater terminated':'legacy filesystem simulation',point,'external recovery twice',reference.size,'application files')
  }
  await inspect(previous)

  async function upgrade(fault){
    await free()
    const job=prepare()
    const updater=run(path.join(job,'rmt-updater.exe'),['beta'],{RMT_TEST_TRIAL_EXIT:fault})
    await until('updater exit',()=>updater.exitCode!==null,110000)
    console.log('Upgrade',fault||'normal',existsSync(result)&&readFileSync(result,'utf8'))
    assert.equal(updater.exitCode,0)
    assert.ok(existsSync(path.join(job,'managed')),'candidate reached managed preflight')
    assert.equal(existsSync(path.join(job,'ready')),!['before-handshake','handshake'].includes(fault))
    const rolledBack=['before-handshake','handshake','ready'].includes(fault)
    if(rolledBack)assert.equal(readFileSync(path.join(job,'test-exit'),'utf8'),fault)
    const target=rolledBack?previous:candidate
    if(rolledBack){
      assert.match(readFileSync(result,'utf8'),/已恢复.*新版提前退出/)
      assert.equal(digest(previous.exe),oldExe)
      assert.deepEqual(snapshot(),before)
    }else{
      assert.match(readFileSync(result,'utf8'),/已更新到/)
      assert.equal(digest(previous.exe),digest(candidate.exe))
    }
    let resumed
    if(fault==='managed-switch'){
      await until('interrupted after a managed switch',()=>existsSync(profile('test-managed-exit')),60000)
      assert.equal(digest(profile(prefs)),before[prefs])
      assert.ok(existsSync(profile('.rmt-plugin-install/defaults.json')))
      assert.ok(existsSync(path.join(previous.root,'.rmt-upgrade')))
      const [id,version,decision]=read(path.join(job,'decision.json'))
      assert.equal(id,path.basename(job).slice('.rmt-update-'.length))
      assert.equal(version,candidate.version)
      assert.equal(decision,'Commit')
      // A later status message is not the source of truth, even after a
      // legacy executable started the update.
      writeFileSync(result,'unrelated status')
      await free()
      resumed=run(previous.exe)
    }
    const main=await connect()
    try{
      if(rolledBack)await check(main,target)
      else {
        // The updater has no authority to confirm execution. Even after
        // resuming the interrupted switch, only installation is committed.
        const {plugins}=await rpc(main,'tools.catalog')
        for(const name of ['rmt-macro','rmt-chat','rmt-ai-service','rmt-macro-service']){
          const p=plugins.find(p=>p.name===name)
          assert.equal(p?.enabled,false,name)
          assert.equal(p.pendingReview,'proposed',name)
          assert.equal(read(profile(prefs))[name],'pending.v1/'+p.stamp)
        }
        assert.deepEqual(await rpc(main,'services.list'),[])
        assert.deepEqual(await originalDraft(main),browserDraft)
        assert.equal(digest(profile(library)),before[library])
        assert.equal(digest(profile(chatFile)),before[chatFile])
        assert.equal(existsSync(profile('plugin-data/v1-rmt-macro-service')),false)
        console.log('PASS interrupted switch cannot inherit legacy execution, background or browser grants')
      }
    }
    finally{
      await main.eval('window.rmtRequestClose();true').catch(()=>{})
      await until('shell closed',()=>main.closed)
      main.close()
    }
    if(resumed)await resumed.exit
    if(rolledBack)assert.deepEqual(snapshot(),before)
    else{
      await free()
      const approved=await launch({home,port,executable:previous.exe})
      try{
        assert.deepEqual(approved.startupReviews,[])
        await workspaceManagement(approved).reviewPending()
        assert.equal(approved.startupReviews.length,1)
        assert.equal(approved.startupReviews[0].approved,true)
        assert.ok(!approved.startupReviews[0].names.includes('rmt-island'))
        await check(approved.main,candidate,!browserDraft.length)
      }finally{assert.equal((await approved.close())?.code,0)}
      const after=snapshot()
      assert.equal(digest(macroFile(home,'library.json')),before[library])
      assert.equal(digest(aiFile(home,'chats',chatId+'.json')),before[chatFile])
      for(const [f,hash] of Object.entries(before)){
        if(f===prefs||f.endsWith('activated')||/rmt-(?:chat|ai-service|macro)/.test(f))continue
        assert.equal(after[f],hash,f)
      }
      assert.equal(existsSync(profile('.rmt-plugin-install/defaults.json')),false)
      assert.equal(existsSync(path.join(previous.root,'.rmt-upgrade')),false)
      for(const name of ['rmt-task-center','rmt-island','removed-sample'])assert.equal(read(profile(prefs))[name],'off')
    }
    console.log('PASS',fault||'normal upgrade','isolated profile and application')
  }
  for(const fault of ['before-handshake','handshake','ready','managed-switch'])await upgrade(fault)
  if(browserDraft.length){
    // The updater cannot consent to any transfer. Reopen the upgraded
    // application with the native test reviewer, never a real desktop.
    await free()
    const app=await launch({home,port,executable:previous.exe})
    try{
      const {toggle,transfer}=workspaceManagement(app)
      for(const deny of [true,false]){
        await toggle('rmt-chat',false)
        await transfer('rmt-chat','browser',deny,draft)
        await toggle('rmt-chat',true)
        await check(app.main,candidate,!deny)
        assert.deepEqual(await originalDraft(app.main),browserDraft)
      }
    }finally{assert.equal((await app.close())?.code,0)}
    console.log('PASS legacy browser draft inaccessible by default, denial respected, explicit transfer preserves original')
    await inspect({...candidate,exe:previous.exe})
  }
}finally{
  if(path.dirname(base)===os.tmpdir()&&path.basename(base).startsWith('rmt-upgrade-recovery-'))
    rmSync(base,{recursive:true,force:true,maxRetries:10,retryDelay:350})
}
