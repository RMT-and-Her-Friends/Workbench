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
const read=file=>JSON.parse(readFileSync(file))
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
function archive(dir){
  const meta=read(path.join(dir,'rmt-version.json'))
  assert.equal(meta.test,true)
  assert.equal(meta.arch,'x64')
  assert.equal(meta.distribution.shell,null)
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
    assert.equal(digest(path.join(home,'plugins.enabled.json')),prefs)
    if(!fault)assert.equal(existsSync(path.join(home,'webview')),false)
  }finally{
    // 回退时升级器按既有行为重新启动旧宿主，仅关闭该临时目录的实例。
    execFileSync('pwsh.exe',['-NoProfile','-Command',`Get-Process -Name rmt-workbench -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:RMT_TEST_EXE } | Stop-Process -ErrorAction Stop; exit 0`],{env:{...env,RMT_TEST_EXE:exe},windowsHide:true})
  }
}
console.log('最小发行试运行中断回退和提交通过')
