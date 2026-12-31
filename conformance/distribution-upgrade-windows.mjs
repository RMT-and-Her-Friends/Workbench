// 仅使用一次性资料和临时公钥，测试包须来自本机隔离构建。
import assert from 'node:assert/strict'
import {execFileSync,spawnSync} from 'node:child_process'
import {createHash,randomUUID,generateKeyPairSync,sign} from 'node:crypto'
import {copyFileSync,readFileSync,writeFileSync,mkdirSync,mkdtempSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {setTimeout as delay} from 'node:timers/promises'
import {upgradeRange} from '../tools/release-variants.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const full=process.env.RMT_ARCHITECTURE_MODE==='full-upgrade'
const port=9564
const read=file=>JSON.parse(readFileSync(file))
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
function archive(dir){
  const meta=read(path.join(dir,'rmt-version.json'))
  assert.equal(meta.test,true)
  assert.equal(meta.arch,'x64')
  if(full)assert.ok(meta.distribution.shell)
  else assert.equal(meta.distribution.shell,null)
  assert.match(meta.version,/^\d+\.\d+\.\d+$/)
  return {meta,zip:path.join(dir,'rmt-workbench-'+meta.version+'-windows-x64.zip')}
}
const old=archive(process.argv[2]),next=archive(process.argv[3])
const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const payload=JSON.stringify({schema:1,test:true,channel:'beta',scope:'workbench',platform:'windows-x64',items:[{
  kind:'workbench',name:'rmt-workbench',version:next.meta.version,displayName:'RMT',origin:'official',
  requires:{host:upgradeRange(next.meta.version)},path:'workbench/fixture.zip',notes:'',size:statSync(next.zip).size,sha256:digest(next.zip)
}]})
for(const fault of ['ready',null]){
  const base=mkdtempSync(path.join(os.tmpdir(),'rmt-min-upgrade-'))
  const root=path.join(base,'app'),home=path.join(base,'home')
  mkdirSync(root);mkdirSync(home)
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',old.zip,'-C',root])
  const exe=path.join(root,'rmt-workbench.exe')
  assert.ok(readFileSync(exe).includes('RMT-ARCHITECTURE-REVIEW-V1'))
  writeFileSync(path.join(home,'plugins.enabled.json'),JSON.stringify({'rmt-chat':'off'}))
  process.env.RMT_WORKBENCH_EXE=exe
  const api=full?await import('./windows.mjs'):null
  if(full){
    assert.equal((await api.getTargets(port)).length,0)
    const app=await api.launch({home,port,executable:exe,approveStartup:false})
    try{
      assert.equal(await app.main.eval("import('./protocol.js').then(m=>m.request('updates.settings')).then(s=>s.host)"),old.meta.version)
    }finally{assert.equal((await app.close())?.code,0)}
    assert.equal(read(path.join(home,'plugins.enabled.json'))['rmt-chat'],'off')
  }
  const oldOwners=new Set(old.meta.distribution.files.map(file=>file.owner))
  const kept=new Set(next.meta.distribution.files.map(file=>file.owner))
  const retired=[...oldOwners].filter(o=>o.startsWith('plugin/')&&!kept.has(o)&&o!=='plugin/'+old.meta.distribution.shell).map(o=>o.slice(7))
  const previous=path.join(home,'plugin-data','v1-rmt-ai-service','fixture')
  mkdirSync(previous,{recursive:true})
  const sentinel=path.join(previous,'history.txt')
  writeFileSync(sentinel,'仅供升级测试的旧资料')
  const prefs=digest(path.join(home,'plugins.enabled.json'))
  writeFileSync(path.join(root,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  const token=randomUUID().replaceAll('-','')
  const job=path.join(root,'.rmt-update-'+token)
  mkdirSync(job)
  for(const f of ['rmt-updater.exe','vcruntime140.dll','vcruntime140_1.dll'])copyFileSync(path.join(root,f),path.join(job,f))
  writeFileSync(path.join(job,'lease'),'')
  copyFileSync(next.zip,path.join(job,'package.zip'))
  writeFileSync(path.join(job,'index.json'),JSON.stringify({payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')}))
  const env={...process.env,RMT_WORKBENCH_HOME:home,RMT_TEST_TRIAL_EXIT:fault||''}
  for(const name of Object.keys(env))if(/^(RMT_AI_|RMT_SERVICE_INPUT_|RMT_INPUT_|WEBVIEW2_USER_DATA_FOLDER$)/i.test(name))delete env[name]
  if(full)env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port='+port+' --mute-audio'
  const result=spawnSync(path.join(job,'rmt-updater.exe'),['beta'],{cwd:job,env,timeout:100000,stdio:'ignore',windowsHide:true})
  try{
    assert.equal(result.status,0)
    const message=readFileSync(path.join(root,'.rmt-update-result'),'utf8')
    console.log(message)
    if(fault)assert.equal(readFileSync(path.join(job,'test-exit'),'utf8'),fault)
    assert.deepEqual(read(path.join(job,'decision.json')),[token,next.meta.version,fault?'Rollback':'Commit'])
    for(let i=0;i<150&&existsSync(path.join(root,'.rmt-upgrade'));i++)await delay(100)
    assert.equal(existsSync(path.join(root,'.rmt-upgrade')),false)
    const expected=fault?old:next
    for(const file of expected.meta.distribution.files)assert.equal(digest(path.join(root,file.path)),file.sha256,file.path)
    assert.deepEqual(read(path.join(root,'rmt-version.json')),expected.meta)
    assert.equal(readFileSync(sentinel,'utf8'),'仅供升级测试的旧资料')
    assert.equal(digest(path.join(home,'plugins.enabled.json')),prefs)
    if(full){
      const target=await api.waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost')&&!t.url.includes('?trial'),40000)
      const main=await api.Cdp.open(target.webSocketDebuggerUrl)
      try{
        await main.wait("document.documentElement.dataset.ready==='true'",{timeout:30000})
        assert.equal(await main.eval("import('./protocol.js').then(m=>m.request('updates.settings')).then(s=>s.host)"),expected.meta.version)
        assert.equal(await main.eval("import('./protocol.js').then(m=>m.request('updates.status')).then(s=>s.ui.activeName)"),expected.meta.distribution.shell)
        if(!fault&&retired.length){
          const status=await main.eval("import('./protocol.js').then(m=>m.request('updates.status')).then(s=>s.plugins.map(p=>({name:p.name,enabled:p.enabled,origin:p.origin})))")
          const retained=status.filter(p=>retired.includes(p.name))
          console.log('退出预装的组件',retired,'旧资料内仍登记',retained)
          assert.deepEqual(retained.filter(p=>p.enabled),[])
        }
        assert.equal(read(path.join(home,'plugins.enabled.json'))['rmt-chat'],'off')
        assert.equal(digest(path.join(home,'plugins.enabled.json')),prefs)
        await main.eval('window.rmtRequestClose();true').catch(()=>{})
        await api.until('等待本次验收外壳关闭',()=>main.closed)
      }finally{main.close()}
    }else if(!fault)assert.equal(existsSync(path.join(home,'webview')),false)
  }finally{
    // 回退时升级器按既有行为重新启动旧宿主，仅关闭该临时目录的实例。
    execFileSync('pwsh.exe',['-NoProfile','-Command',`Get-Process -Name rmt-workbench -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:RMT_TEST_EXE } | Stop-Process -ErrorAction Stop; exit 0`],{env:{...env,RMT_TEST_EXE:exe},windowsHide:true})
  }
}
console.log((full?'完整':'最小')+'发行试运行中断回退和提交通过')
