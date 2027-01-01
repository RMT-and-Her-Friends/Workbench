import assert from 'node:assert/strict'
import {execFileSync,spawn,spawnSync} from 'node:child_process'
import {createHash,generateKeyPairSync,randomUUID,sign} from 'node:crypto'
import {copyFileSync,existsSync,mkdirSync,mkdtempSync,readFileSync,rmSync,statSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {Cdp,getTargets,launch,until,waitTarget} from '../helpers/windows.mjs'
import {seedUpgradeLibrary} from '../distribution/upgrade-target.mjs'
import {create} from '../../packs/plugin-studio/templates.js'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_DISTRIBUTION,'1')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const shell='rmt-workbench-ui',exe='rmt-workbench.exe',updater='rmt-updater.exe'
for(const binary of [exe,updater])
  assert.ok(readFileSync(path.join(source,binary)).includes('RMT-DISTRIBUTION-TEST-V1'))
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-update-recovery-'))
const root=path.join(base,'app'),home=path.join(base,'home'),port=9677
const token=randomUUID().replaceAll('-',''),job=path.join(root,'.rmt-update-'+token)
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const put=(file,value)=>writeFileSync(file,JSON.stringify(value))
const read=file=>JSON.parse(readFileSync(file))
const rpc=(main,method)=>main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+"))")
const free=()=>until('isolated WebView port is free',async()=>!(await getTargets(port)).length)

async function inspect(main){
  const {host,settings}=await rpc(main,'updates.settings')
  assert.equal(settings.autoCheck,false)
  assert.equal(settings.channel,'stable')
  const {ui,plugins}=await rpc(main,'updates.status')
  assert.equal(ui.activeName,shell)
  const plugin=plugins.find(p=>p.name==='offline-meter')
  assert.equal(plugin.enabled,false)
  assert.ok(plugin.stamp)
  assert.deepEqual(await rpc(main,'services.list'),[])
  return {host,shell:ui.activeVersion,stamp:plugin.stamp}
}

try{
  const runtime=['vcruntime140.dll',...(process.arch==='ia32'?[]:['vcruntime140_1.dll'])]
  const files=[exe,updater,...runtime,'plugins/'+shell+'.zip']
  mkdirSync(path.join(root,'plugins'),{recursive:true})
  for(const file of files)copyFileSync(path.join(source,file),path.join(root,file))
  const meter=path.join(home,'plugins','offline-meter')
  mkdirSync(meter,{recursive:true})
  const sample=create('tasks','offline-meter','离线计数')
  const manifest=JSON.parse(sample['plugin.json'])
  const ext=manifest.extensions['local.rmt.workbench']
  ext.requires.runtime={node:'>=22'}
  ext.runtimeService={api:1,script:'server.mjs',background:true,provides:{echo:1},
    contract:{requires:['echo.read'],operations:{say:{timeout:30000}}}}
  sample['plugin.json']=JSON.stringify(manifest)
  // A mistaken reactivation would append a second line to this isolated record.
  const log=path.join(base,'writes.log')
  writeFileSync(log,'original\n')
  sample['server.mjs']="import {appendFileSync} from 'node:fs';appendFileSync("+JSON.stringify(log)+",'unexpected\\n')"
  for(const [file,text] of Object.entries(sample))writeFileSync(path.join(meter,file),text)
  put(path.join(home,'plugins.enabled.json'),{'offline-meter':'off'})
  put(path.join(home,'distribution.json'),{channel:'stable',autoCheck:false})
  const version=readFileSync('Cargo.toml','utf8').match(/\[package\]\s+name = "rmt-workbench"\s+version = "([^"]+)"/)[1]
  const [major,minor,patch]=version.split('.')
  const target=[major,minor,parseInt(patch,10)+1].join('.')
  const mark='rmt-version.json'
  const distribution={schema:1,shell,files:files.map(file=>({
    path:file,owner:file.startsWith('plugins/')?'plugin/'+shell:'host',sha256:digest(path.join(root,file))
  }))}
  const marker={version,test:true,arch:process.arch==='ia32'?'x86':process.arch,distribution}
  put(path.join(root,mark),marker)
  await free()
  const old=await launch({home,port,executable:path.join(root,exe),cwd:root})
  let expected
  try{
    expected=await inspect(old.main)
    assert.equal(expected.host,version)
  }finally{assert.equal((await old.close())?.code,0)}
  await free()

  // Sign an intact test package whose release marker disagrees with the binary.
  // The real trial must reject it before publishing a commit decision.
  const candidate=path.join(base,'candidate')
  mkdirSync(path.join(candidate,'plugins'),{recursive:true})
  for(const file of files)copyFileSync(path.join(root,file),path.join(candidate,file))
  put(path.join(candidate,mark),{...marker,version:target})
  mkdirSync(job)
  for(const file of [updater,...runtime])copyFileSync(path.join(root,file),path.join(job,file))
  writeFileSync(path.join(job,'lease'),'')
  const zip=path.join(job,'package.zip')
  execFileSync('tar.exe',['-a','-cf',zip,'--',...files,mark],{cwd:candidate,windowsHide:true})
  const sha256=digest(zip)
  const {privateKey,publicKey}=generateKeyPairSync('ed25519')
  writeFileSync(path.join(root,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  const payload=JSON.stringify({schema:2,test:true,channel:'beta',scope:'workbench',platform:'variants',items:[{
    kind:'workbench',name:'rmt-workbench',version:target,displayName:'RMT',origin:'official',
    requires:{host:'='+version,platform:{os:'windows',arch:marker.arch}},
    path:'workbench/fixture.zip',notes:'',size:statSync(zip).size,sha256
  }]})
  put(path.join(job,'index.json'),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})

  // Created after staging the package. Recovery may only move program files.
  const checkStore=seedUpgradeLibrary(home)
  const preferences=digest(path.join(home,'plugins.enabled.json'))
  const env={...process.env,RMT_WORKBENCH_HOME:home,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port+' --mute-audio'}
  for(const key of Object.keys(env))if(/^(RMT_AI_|RMT_SERVICE_INPUT_|RMT_INPUT_|WEBVIEW2_USER_DATA_FOLDER$)/i.test(key))delete env[key]
  const update=spawn(path.join(job,updater),['beta'],{cwd:job,env,windowsHide:true,stdio:'ignore'})
  await until('updater returns',()=>update.exitCode!==null,110000)
  const result=readFileSync(path.join(root,'.rmt-update-result'),'utf8')
  assert.equal(update.exitCode,0,result)
  const page=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost')&&!t.url.includes('?trial'),40000)
  const main=await Cdp.open(page.webSocketDebuggerUrl)
  try{
    await main.wait("document.documentElement.dataset.ready==='true'",{timeout:30000})
    assert.match(result,/已恢复/)
    assert.ok(result.includes(version),result)
    assert.deepEqual(read(path.join(job,'decision.json')),[token,target,'Rollback'])
    assert.ok(existsSync(path.join(job,'moves.json')))
    assert.ok(!existsSync(path.join(root,'.rmt-upgrade')))
    assert.deepEqual(read(path.join(root,mark)),marker)
    for(const file of distribution.files)assert.equal(digest(path.join(root,file.path)),file.sha256,file.path)
    assert.deepEqual(await inspect(main),expected)
    assert.equal(digest(path.join(home,'plugins.enabled.json')),preferences)
    assert.equal(readFileSync(log,'utf8'),'original\n')
    checkStore()
    console.log('PASS automatic rollback, old settings, disabled plugin, no replay, new macro data retained',
      {...expected,target,token,sha256,result})
  }finally{
    await main.eval('window.rmtRequestClose();true').catch(()=>{})
    await until('restored app closed',()=>main.closed)
    main.close()
  }
  await free()
  // The independent management path runs outside the affected installation.
  const external=mode=>spawnSync(path.join(source,updater),[mode],{cwd:job,env,windowsHide:true,timeout:60000})
  const report=()=>readFileSync(path.join(job,'recovery-status.txt'),'utf8')
  assert.equal(external('--status').status,0)
  assert.ok(report().includes('已回退至 '+version),report())
  const decision=path.join(job,'decision.json')
  put(decision,['another-job',target,'Commit'])
  const evidence=[decision,path.join(job,'moves.json'),path.join(job,'update-result.txt'),
    path.join(root,mark),path.join(root,exe),path.join(home,'plugins.enabled.json'),log]
  const before=evidence.map(digest)
  assert.notEqual(external('--status').status,0)
  assert.match(report(),/无法确认可用版本/)
  assert.notEqual(external('--recover').status,0)
  assert.deepEqual(evidence.map(digest),before)
  checkStore()
  console.log('PASS independent version check and conflicting decision preserves installed files, logs and profile')
}finally{
  assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
  assert.ok(path.basename(base).startsWith('rmt-update-recovery-'))
  rmSync(base,{recursive:true,force:true,maxRetries:10,retryDelay:350})
}
