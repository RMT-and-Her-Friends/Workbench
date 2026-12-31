// 仅在独立非输入桌面使用两份带清单的调试测试包和一次性资料。
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {createHash,randomUUID,generateKeyPairSync,sign} from 'node:crypto'
import {once} from 'node:events'
import {copyFileSync,readFileSync,writeFileSync,mkdirSync,readdirSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import {macroPackages,upgradePair,plannedUpdates,seedUpgradeLibrary} from './upgrade-target.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'
assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const {base,previous,candidate,cleanup}=upgradePair(process.argv[2],process.argv[3])
const home=path.join(base,'profile')
const read=file=>JSON.parse(readFileSync(file))
function put(file,obj){
  mkdirSync(path.dirname(file),{recursive:true})
  writeFileSync(file,JSON.stringify(obj))
}
const hash=b=>createHash('sha256').update(b).digest('hex')
const digest=file=>hash(readFileSync(file))
console.log('升级恢复测试包',previous.version,digest(previous.zip),candidate.version,digest(candidate.zip))
process.env.RMT_WORKBENCH_EXE=candidate.exe
const {until,Cdp,waitTarget,getTargets,launch}=await import('../helpers/windows.mjs')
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
// 用工作区自己的面板保存偏好。重启后只核对快捷入口，不运行宏。
async function checkLauncher(macro,initial){
  await macro.eval("document.querySelector('[data-role=macro-launcher]').click();true")
  await macro.wait("!document.querySelector('#macro-launcher').hidden")
  if(initial){
    await macro.wait("document.querySelector('[data-role=launcher-macro]').value==='hold'&&!document.querySelector('[data-role=launcher-add]').disabled")
    await macro.eval("document.querySelector('[data-role=launcher-add]').click();document.querySelector('[data-role=launcher-list]').click();true")
  }
  await macro.wait("!!document.querySelector('#macro-launcher .launch-tile[data-entry=hold]')")
  assert.deepEqual(await macro.eval("JSON.parse(workspaceStorage.getItem('sidebar.macroLauncher'))"),{layout:'list',entries:[{id:'hold'}]})
  await macro.eval("document.querySelector('[data-role=launcher-close]').click();true")
}
let previousMacros
async function check(main,app){
  assert.equal((await rpc(main,'updates.settings')).host,app.version)
  const {ui}=await rpc(main,'updates.status')
  assert.equal(ui.activeName,app.shell)
  assert.equal(ui.activeVersion,app.versions[app.shell])
  const {plugins}=await rpc(main,'tools.catalog')
  const macros=plugins.filter(p=>macroPackages.includes(p.name))
  const initial=!previousMacros
  for(const name of macroPackages){
    const plugin=macros.find(p=>p.name===name)
    assert.equal(plugin?.enabled,true,name)
    assert.equal(plugin.version,app.versions[name],name)
  }
  if(app===previous){
    if(initial){
      for(const name of ['rmt-island','rmt-task-center'])
        assert.equal(plugins.find(p=>p.name===name)?.enabled,true,'原测试包须已安装并启用 '+name)
      assert.deepEqual(plannedUpdates(candidate,plugins,macroPackages),macroPackages,
        '受管安装中断场景要求目标包升级两个宏插件，仅修改宿主版本不会触发切换')
      previousMacros=macros.map(p=>[p.name,p.version,p.stamp,p.enabled]).sort()
    }
    assert.deepEqual(macros.map(p=>[p.name,p.version,p.stamp,p.enabled]).sort(),previousMacros)
  }
  await main.wait("!!document.querySelector('button[data-workspace=rmt-macro]')")
  const macro=await main.workspace('rmt-macro')
  await macro.wait("!!document.querySelector('[data-macro-id=hold]')")
  await checkLauncher(macro,initial)
}
async function inspect(app){
  await free()
  const instance=await launch({home,port,executable:previous.exe})
  try{await check(instance.main,app)}
  finally{assert.equal((await instance.close())?.code,0)}
}
const profile=file=>path.join(home,file)
const prefs='plugins.enabled.json'
function snapshot(){
  const map={}
  for(const rel of [prefs,'keep','plugins.permissions.json','drafts','plugins','.rmt-plugin-install']){
    const files=statSync(profile(rel)).isDirectory()?readdirSync(profile(rel),{recursive:true}).map(p=>path.join(rel,p)):[rel]
    for(const f of files)if(statSync(profile(f)).isFile())map[f]=digest(profile(f))
  }
  console.log('Profile snapshot',Object.keys(map).length,hash(JSON.stringify(map)),map[prefs])
  return map
}
try{
  const checkStore=seedUpgradeLibrary(home)
  put(profile('keep'),{untouched:true})
  put(profile('plugins.permissions.json'),{sample:{stamp:'v1',default:'prompt',tools:{}}})
  put(profile('drafts/keep.json'),{text:'保留编辑'})
  await inspect(previous)
  checkStore()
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
      requires:{host:candidate.range},path:'workbench/fixture.zip',notes:'',size:statSync(candidate.zip).size,sha256:digest(candidate.zip)
    }]})
    put(path.join(job,'index.json'),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})
    return job
  }
  // Recovery runs outside the installation. Check every original file
  // after both passes, including the updater and the optional components.
  const reference=new Map(readdirSync(previous.root,{recursive:true}).filter(name=>statSync(path.join(previous.root,name)).isFile())
    .map(name=>[name,digest(path.join(previous.root,name))]))
  const recover=async(job,expectConflict=false)=>{
    const updater=run(path.join(candidate.root,'rmt-updater.exe'),['--recover'],{},job)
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
    checkStore()
  }
  for(const point of ['old-moved','new-installed','undo']){
    const job=prepare()
    const updater=run(path.join(job,'rmt-updater.exe'),['beta'],{RMT_TEST_UPDATER_EXIT:point,RMT_TEST_TRIAL_EXIT:'before-handshake'})
    await until('updater interrupted',()=>updater.exitCode!==null,90000)
    assert.equal(updater.exitCode,78,existsSync(result)&&readFileSync(result,'utf8'))
    assert.ok(existsSync(path.join(job,'moves.json')))
    assert.equal(existsSync(previous.exe),point==='new-installed')
    if(point==='new-installed'){
      const changed=path.join(previous.root,'rmt-version.json')
      const saved=readFileSync(changed)
      const edited=Buffer.concat([saved,Buffer.from('\n')])
      writeFileSync(changed,edited)
      await recover(job,true)
      assert.deepEqual(readFileSync(changed),edited)
      writeFileSync(changed,saved)
    }
    await recover(job)
    await recover(job)
    console.log('通过，更新器中断后连续两次从移动日志恢复',point,reference.size,'个程序文件')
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
      // 重启时以持久化决定为准，随后写入的状态文案不影响恢复方向。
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
        for(const name of macroPackages){
          const p=plugins.find(p=>p.name===name)
          assert.equal(p?.version,candidate.versions[name],name)
          assert.equal(p.enabled,false,name)
          assert.equal(p.pendingReview,'proposed',name)
          assert.equal(read(profile(prefs))[name],'pending.v1/'+p.stamp)
        }
        assert.deepEqual(await rpc(main,'services.list'),[])
        checkStore()
        console.log('通过，受管安装中断后仍须单独确认插件执行，未启动后台服务')
      }
    }
    finally{
      await main.eval('window.rmtRequestClose();true').catch(()=>{})
      await until('shell closed',()=>main.closed)
      main.close()
    }
    if(resumed)await resumed.exit
    if(rolledBack){
      assert.deepEqual(snapshot(),before)
      checkStore()
    }else{
      await free()
      const approved=await launch({home,port,executable:previous.exe})
      try{
        assert.deepEqual(approved.startupReviews,[])
        await workspaceManagement(approved).reviewPending()
        assert.equal(approved.startupReviews.length,1)
        assert.equal(approved.startupReviews[0].approved,true)
        assert.deepEqual(approved.startupReviews[0].names.toSorted(),macroPackages.toSorted())
        await check(approved.main,candidate)
      }finally{assert.equal((await approved.close())?.code,0)}
      const after=snapshot()
      checkStore()
      for(const [f,hash] of Object.entries(before)){
        if(f===prefs||f===path.join('.rmt-plugin-install','activated'))continue
        if(macroPackages.some(name=>f.startsWith(path.join('plugins',name)+path.sep)
          ||f===path.join('.rmt-plugin-install',name+'.json')))continue
        assert.equal(after[f],hash,f)
      }
      assert.equal(existsSync(profile('.rmt-plugin-install/defaults.json')),false)
      assert.equal(existsSync(path.join(previous.root,'.rmt-upgrade')),false)
      for(const name of ['rmt-task-center','rmt-island','removed-sample'])assert.equal(read(profile(prefs))[name],'off')
    }
    console.log('PASS',fault||'normal upgrade','isolated profile and application')
  }
  for(const fault of ['before-handshake','handshake','ready','managed-switch'])await upgrade(fault)
  await inspect(candidate)
  checkStore()
  console.log('通过，升级后重启仍可打开原宏库，快捷启动设置和服务存储实例未变')
}finally{
  cleanup()
}
