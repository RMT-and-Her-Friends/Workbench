// 仅使用一次性资料和临时公钥，测试包须来自本机隔离构建。
import assert from 'node:assert/strict'
import {execFileSync,spawnSync} from 'node:child_process'
import {createHash,randomUUID,generateKeyPairSync,sign} from 'node:crypto'
import {cpSync,copyFileSync,readFileSync,writeFileSync,mkdirSync,mkdtempSync,existsSync,statSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {setTimeout as delay} from 'node:timers/promises'
import {compareVersions} from '../../tools/check-release-versions.mjs'
import {upgradeRange} from '../../tools/release/release-variants.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const full=process.env.RMT_ARCHITECTURE_MODE==='full-upgrade'
const port=9564
const read=file=>JSON.parse(readFileSync(file))
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
function archive(dir){
  const meta=read(path.join(dir,'rmt-version.json'))
  assert.equal(meta.test,true)
  assert.equal(meta.arch,'x64')
  assert.equal(meta.distribution?.schema,1)
  if(full)assert.ok(meta.distribution.shell)
  else assert.equal(meta.distribution.shell,null)
  assert.match(meta.version,/^\d+\.\d+\.\d+$/)
  upgradeRange(meta.version)
  return {meta,zip:path.join(dir,'rmt-workbench-'+meta.version+'-windows-x64.zip')}
}
const old=archive(process.argv[2]),next=archive(process.argv[3])
const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const successor=full&&process.env.RMT_TEST_SUCCESSOR?archive(process.env.RMT_TEST_SUCCESSOR):null
assert.ok(compareVersions(next.meta.version,old.meta.version)>0)
if(successor)assert.ok(compareVersions(successor.meta.version,next.meta.version)>0)
const request=(page,method,params={})=>page.eval(
  "import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
const disabled='rmt-task-center',removed='rmt-island',local='text-utils'
const choices=full&&[disabled,removed].every(name=>[old,next].every(pkg=>
  pkg.meta.distribution.files.some(f=>f.owner==='plugin/'+name)))
async function checkChoices(page,stamp){
  const {plugins}=await request(page,'tools.catalog')
  assert.equal(plugins.find(p=>p.name===disabled)?.enabled,false)
  assert.equal(plugins.some(p=>p.name===removed),false)
  const independent=plugins.find(p=>p.name===local)
  assert.equal(independent?.stamp,stamp)
  assert.equal(independent.enabled,true)
}
// 只有预装内容发生变化时才允许新增或刷新待确认修订，既有用户选择逐项核对。
async function checkPending(page,home,before,from,to){
  const expected={...before}
  const {plugins}=await request(page,'tools.catalog')
  const oldFiles=new Map(from.meta.distribution.files.map(f=>[f.path,f.sha256]))
  const current=read(path.join(home,'plugins.enabled.json'))
  for(const [name,setting] of Object.entries(current)){
    if(setting===before[name])continue
    assert.ok(!Object.hasOwn(before,name)||before[name].startsWith('pending.v1/'),name)
    assert.ok(to.meta.distribution.files.some(f=>f.owner==='plugin/'+name&&oldFiles.get(f.path)!==f.sha256),name)
    const p=plugins.find(plugin=>plugin.name===name)
    assert.ok(p?.compatible,name)
    assert.equal(p.enabled,false,name)
    assert.equal(p.pendingReview,'proposed',name)
    assert.equal(p.activation,null,name)
    assert.equal(p.serviceBindings,null,name)
    assert.match(p.stamp,/^[a-f0-9]{64}$/)
    expected[name]='pending.v1/'+p.stamp
  }
  assert.deepEqual(current,expected)
  assert.deepEqual(await request(page,'services.list'),[])
  assert.equal(existsSync(path.join(home,'plugin-data','v1-rmt-macro-service')),false)
}
for(const fault of ['ready',null]){
  const base=mkdtempSync(path.join(os.tmpdir(),'rmt-min-upgrade-'))
  const root=path.join(base,'app'),home=path.join(base,'home')
  mkdirSync(root);mkdirSync(home)
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',old.zip,'-C',root])
  const exe=path.join(root,'rmt-workbench.exe')
  assert.ok(readFileSync(exe).includes('RMT-ARCHITECTURE-REVIEW-V1'))
  writeFileSync(path.join(home,'plugins.enabled.json'),JSON.stringify({'retained-plugin':'off'}))
  process.env.RMT_WORKBENCH_EXE=exe
  const independent=path.join(home,'plugins',local)
  cpSync(new URL('../../packs/examples/text-utils/',import.meta.url),independent,{recursive:true})
  const manifest=path.join(independent,'plugin.json')
  const original=digest(manifest)
  let stamp
  const api=full?await import('../helpers/windows.mjs'):null
  if(full){
    assert.equal((await api.getTargets(port)).length,0)
    const app=await api.launch({home,port,executable:exe,approveStartup:false})
    try{
      assert.equal(await app.main.eval("import('./protocol.js').then(m=>m.request('updates.settings')).then(s=>s.host)"),old.meta.version)
      if(choices){
        const {plugins}=await request(app.main,'tools.catalog')
        const revision=name=>{
          const entry=plugins.find(p=>p.name===name)
          assert.ok(entry?.stamp,name)
          return {name,stamp:entry.stamp}
        }
        stamp=revision(local).stamp
        await request(app.main,'plugins.setEnabled',{...revision(local),enabled:true})
        for(const name of [disabled,removed])
          await request(app.main,'plugins.setEnabled',{...revision(name),enabled:false})
        await request(app.main,'updates.uninstall',revision(removed))
        await checkChoices(app.main,stamp)
      }
    }finally{assert.equal((await app.close())?.code,0)}
    assert.equal(read(path.join(home,'plugins.enabled.json'))['retained-plugin'],'off')
  }
  const previous=path.join(home,'plugin-data','v1-retained-plugin','fixture')
  mkdirSync(previous,{recursive:true})
  const sentinel=path.join(previous,'history.txt')
  writeFileSync(sentinel,'仅供升级测试的旧资料')
  writeFileSync(path.join(root,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  // 可选第二次升级沿用第一次成功安装的程序文件、密钥、作业证据和用户资料。
  async function attempt(from,to,fault,source){
    if(source)await api.until('等待前一版本释放调试端口',async()=>(await api.getTargets(port)).length===0)
    const payload=JSON.stringify({schema:1,test:true,channel:'beta',scope:'workbench',platform:'windows-x64',items:[{
      kind:'workbench',name:'rmt-workbench',version:to.meta.version,displayName:'RMT',origin:'official',
      requires:{host:upgradeRange(to.meta.version)},path:'workbench/fixture.zip',notes:'',size:statSync(to.zip).size,sha256:digest(to.zip)
    }]})
    const oldOwners=new Set(from.meta.distribution.files.map(file=>file.owner))
    const kept=new Set(to.meta.distribution.files.map(file=>file.owner))
    const retired=[...oldOwners].filter(o=>o.startsWith('plugin/')&&!kept.has(o)&&o!=='plugin/'+from.meta.distribution.shell).map(o=>o.slice(7))
    const before=read(path.join(home,'plugins.enabled.json'))
    const checkManaged=full&&!fault
    const prefs=digest(path.join(home,'plugins.enabled.json'))
    const token=randomUUID().replaceAll('-','')
    const job=path.join(root,'.rmt-update-'+token)
    mkdirSync(job)
    for(const f of ['rmt-updater.exe','vcruntime140.dll','vcruntime140_1.dll'])copyFileSync(path.join(root,f),path.join(job,f))
    writeFileSync(path.join(job,'lease'),'')
    copyFileSync(to.zip,path.join(job,'package.zip'))
    writeFileSync(path.join(job,'index.json'),JSON.stringify({payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')}))
    const env={...process.env,RMT_WORKBENCH_HOME:home,RMT_TEST_TRIAL_EXIT:fault||''}
    for(const name of Object.keys(env))if(/^(RMT_AI_|RMT_SERVICE_INPUT_|RMT_INPUT_|WEBVIEW2_USER_DATA_FOLDER$)/i.test(name))delete env[name]
    if(full)env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port='+port+' --mute-audio'
    const result=spawnSync(path.join(job,'rmt-updater.exe'),['beta'],{cwd:job,env,timeout:100000,stdio:'ignore',windowsHide:true})
    try{
      assert.ifError(result.error)
      assert.equal(result.status,0)
      const message=readFileSync(path.join(root,'.rmt-update-result'),'utf8')
      console.log(message)
      if(fault)assert.equal(readFileSync(path.join(job,'test-exit'),'utf8'),fault)
      assert.deepEqual(read(path.join(job,'decision.json')),[token,to.meta.version,fault?'Rollback':'Commit'])
      for(let i=0;i<150&&existsSync(path.join(root,'.rmt-upgrade'));i++)await delay(100)
      assert.equal(existsSync(path.join(root,'.rmt-upgrade')),false)
      const expected=fault?from:to
      for(const file of expected.meta.distribution.files)assert.equal(digest(path.join(root,file.path)),file.sha256,file.path)
      assert.deepEqual(read(path.join(root,'rmt-version.json')),expected.meta)
      if(source){
        const shell=from.meta.distribution.shell
        const zip='plugins/'+shell+'.zip'
        const backup=path.join(job,'backup',zip)
        const marker=readFileSync(path.join(root,'.rmt-installed-job'),'utf8')
        assert.equal(marker,fault?source:token)
        assert.equal(existsSync(path.join(root,zip)),!!fault)
        assert.equal(existsSync(backup),!fault)
        const file=from.meta.distribution.files.find(f=>f.path===zip)
        assert.equal(digest(fault?path.join(root,zip):backup),file.sha256)
        if(!fault){
          const report=read(path.join(job,'retirement.json'))
          assert.equal(report.source,source)
          assert.equal(report.plugins[shell],'已移至本次升级备份')
        }
        console.log(fault?'二次升级中断后原外壳和来源记录未变':'二次升级确认原外壳整包已移入本次备份')
      }
      assert.equal(digest(manifest),original)
      assert.equal(readFileSync(sentinel,'utf8'),'仅供升级测试的旧资料')
      if(!checkManaged)assert.equal(digest(path.join(home,'plugins.enabled.json')),prefs)
      if(full){
        const target=await api.waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost')&&!t.url.includes('?trial'),40000)
        const main=await api.Cdp.open(target.webSocketDebuggerUrl)
        try{
          await main.wait("document.documentElement.dataset.ready==='true'",{timeout:30000})
          assert.equal(await main.eval("import('./protocol.js').then(m=>m.request('updates.settings')).then(s=>s.host)"),expected.meta.version)
          assert.equal(await main.eval("import('./protocol.js').then(m=>m.request('updates.status')).then(s=>s.ui.activeName)"),expected.meta.distribution.shell)
          if(checkManaged)await checkPending(main,home,before,from,to)
          if(choices){
            await checkChoices(main,stamp)
            assert.equal(digest(manifest),original)
            console.log(fault?'回退':'升级','保留停用、卸载选择与独立安装修订')
          }
          if(!fault&&retired.length){
            const status=await main.eval("import('./protocol.js').then(m=>m.request('updates.status')).then(s=>s.plugins.map(p=>({name:p.name,enabled:p.enabled,origin:p.origin})))")
            const retained=status.filter(p=>retired.includes(p.name))
            console.log('退出预装的组件',retired,'旧资料内仍登记',retained)
            assert.deepEqual(retained.filter(p=>p.enabled),[])
          }
          assert.equal(read(path.join(home,'plugins.enabled.json'))['retained-plugin'],'off')
          if(!checkManaged)assert.equal(digest(path.join(home,'plugins.enabled.json')),prefs)
          await main.eval('window.rmtRequestClose();true').catch(()=>{})
          await api.until('等待本次验收外壳关闭',()=>main.closed)
        }finally{main.close()}
      }else if(!fault)assert.equal(existsSync(path.join(home,'webview')),false)
    }finally{
      // 回退时升级器按既有行为重新启动旧宿主，仅关闭该临时目录的实例。
      execFileSync('pwsh.exe',['-NoProfile','-Command',`Get-Process -Name rmt-workbench -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:RMT_TEST_EXE } | Stop-Process -ErrorAction Stop; exit 0`],{env:{...env,RMT_TEST_EXE:exe},windowsHide:true})
    }
    return token
  }
  const source=await attempt(old,next,fault)
  if(!fault&&successor){
    assert.ok(choices,'两跳升级必须验证用户选择')
    for(const name of [disabled,removed])
      assert.ok(successor.meta.distribution.files.some(f=>f.owner==='plugin/'+name),name)
    const shell=next.meta.distribution.shell
    assert.equal(shell,old.meta.distribution.shell)
    assert.notEqual(successor.meta.distribution.shell,shell)
    assert.ok(!successor.meta.distribution.files.some(f=>f.owner==='plugin/'+shell))
    assert.equal(readFileSync(path.join(root,'.rmt-installed-job'),'utf8'),source)
    for(const interruption of ['ready',null])await attempt(next,successor,interruption,source)
  }
}
console.log((full?'完整':'最小')+'发行试运行中断回退和提交通过')
